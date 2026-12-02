//! `sql-surface.md` 剩余 ◐ 项的收敛：枚举 MIN/MAX、`DEFAULT` 关键字、非数组下标、
//! `VACUUM [ANALYZE]`、`ALTER DOMAIN`、`HASH`/`DEFAULT` 分区。
//!
//! 表空间/存储参数改为显式 `0A000`（见 `copy_and_ddl.rs`）。

use dayudb::{AuditMode, Database, Durability, Options, Session};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    (dir, database)
}

fn rows(session: &mut Session, sql: &str) -> Vec<Vec<String>> {
    session
        .query(sql, &[])
        .unwrap()
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn column(session: &mut Session, sql: &str, index: usize) -> Vec<String> {
    rows(session, sql)
        .into_iter()
        .map(|row| row[index].clone())
        .collect()
}

fn code(session: &mut Session, sql: &str) -> String {
    session
        .execute(sql, &[])
        .err()
        .map(|error| error.sqlstate().to_string())
        .unwrap_or_default()
}

#[test]
fn enum_min_max_use_definition_order() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TYPE mood AS ENUM ('zebra', 'apple', 'mango')", &[])
        .unwrap();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, m mood)", &[])
        .unwrap();
    session
        .execute(
            "INSERT INTO t VALUES (1,'mango'),(2,'zebra'),(3,'apple')",
            &[],
        )
        .unwrap();
    // 定义顺序是 zebra < apple < mango（字典序不同）。
    assert_eq!(
        rows(&mut session, "SELECT min(m), max(m) FROM t"),
        vec![vec!["zebra", "mango"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT min(m) FROM t WHERE id = 1"),
        vec![vec!["mango"]]
    );
}

#[test]
fn default_keyword_positions() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE t (id BIGSERIAL PRIMARY KEY, v TEXT DEFAULT 'x', n BIGINT)",
            &[],
        )
        .unwrap();
    // `DEFAULT` 作为 INSERT 值
    session
        .execute("INSERT INTO t (id, v, n) VALUES (DEFAULT, DEFAULT, 1)", &[])
        .unwrap();
    // `DEFAULT VALUES`
    session
        .execute("INSERT INTO t DEFAULT VALUES", &[])
        .unwrap();
    // `UPDATE ... SET c = DEFAULT`
    session
        .execute("UPDATE t SET v = DEFAULT WHERE n = 1", &[])
        .unwrap();
    assert_eq!(
        column(&mut session, "SELECT v FROM t ORDER BY id", 0),
        ["x", "x"]
    );
    // 其它位置的 `DEFAULT` 报错（不是静默值）。
    assert_eq!(code(&mut session, "SELECT DEFAULT"), "42601");
    assert_eq!(
        code(&mut session, "SELECT n FROM t WHERE n = DEFAULT"),
        "42601"
    );
}

#[test]
fn subscripting_non_arrays_is_rejected() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'a')", &[])
        .unwrap();
    // 普通列不能下标。
    assert_eq!(code(&mut session, "SELECT id[1] FROM t"), "42804");
    assert_eq!(code(&mut session, "SELECT v[1] FROM t"), "42804");
    // 目录 view 的 int2vector 家族保留宽松行为（psql `\d` 依赖）。
    assert!(session.query("SELECT indkey[0] FROM pg_index", &[]).is_ok());
}

#[test]
fn vacuum_options() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    // 普通 VACUUM 是空操作；VACUUM ANALYZE 会真跑统计。
    session.execute("VACUUM t", &[]).unwrap();
    session.execute("VACUUM", &[]).unwrap();
    session.execute("VACUUM ANALYZE t", &[]).unwrap();
    session.execute("VACUUM (ANALYZE, VERBOSE) t", &[]).unwrap();
    let stats = rows(&mut session, "SELECT count(*) FROM pg_statistic_ext");
    assert_eq!(stats.len(), 1);
    // FULL / FREEZE 无法在 LSM 上实现。
    assert_eq!(code(&mut session, "VACUUM FULL t"), "0A000");
    assert_eq!(code(&mut session, "VACUUM FREEZE t"), "0A000");
    assert_eq!(code(&mut session, "VACUUM (SKIP_LOCKED) t"), "0A000");
}

#[test]
fn alter_domain_actions() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE DOMAIN pos AS BIGINT CHECK (VALUE > 0) DEFAULT 7",
            &[],
        )
        .unwrap();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, n pos)", &[])
        .unwrap();
    // 域的 DEFAULT 对已有列动态生效。
    session
        .execute("INSERT INTO t (id) VALUES (1)", &[])
        .unwrap();
    session
        .execute("ALTER DOMAIN pos SET DEFAULT 9", &[])
        .unwrap();
    session
        .execute("INSERT INTO t (id) VALUES (2)", &[])
        .unwrap();
    assert_eq!(
        column(&mut session, "SELECT n FROM t ORDER BY id", 0),
        ["7", "9"]
    );
    // ADD CONSTRAINT 校验已有行；之后对新写入动态生效。
    assert_eq!(
        code(
            &mut session,
            "ALTER DOMAIN pos ADD CONSTRAINT small CHECK (VALUE < 8)"
        ),
        "23514"
    );
    session
        .execute(
            "ALTER DOMAIN pos ADD CONSTRAINT upper CHECK (VALUE < 100)",
            &[],
        )
        .unwrap();
    assert_eq!(code(&mut session, "INSERT INTO t VALUES (3, 500)"), "23514");
    // DROP CONSTRAINT 立即停止校验。
    session
        .execute("ALTER DOMAIN pos DROP CONSTRAINT pos_check1", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (4, 500)", &[])
        .unwrap();
    // NOT NULL 动态生效。
    session
        .execute("ALTER DOMAIN pos SET NOT NULL", &[])
        .unwrap();
    assert_eq!(
        code(&mut session, "INSERT INTO t (id, n) VALUES (5, NULL)"),
        "23502"
    );
    session
        .execute("ALTER DOMAIN pos DROP NOT NULL", &[])
        .unwrap();
    session
        .execute("INSERT INTO t (id, n) VALUES (6, NULL)", &[])
        .unwrap();
    // RENAME 会同步引用列的声明类型。
    session
        .execute("ALTER DOMAIN pos RENAME TO positive", &[])
        .unwrap();
    assert_eq!(
        rows(
            &mut session,
            "SELECT udt_name FROM information_schema.columns WHERE table_name = 't' AND column_name = 'n'"
        ),
        vec![vec!["positive"]]
    );
    // 改名后仍能写入并按新约束校验。
    assert_eq!(code(&mut session, "INSERT INTO t VALUES (7, -1)"), "23514");
}

#[test]
fn hash_partitioning_routes_rows() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE h (id BIGINT, v TEXT, PRIMARY KEY (id)) PARTITION BY HASH (id)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "CREATE TABLE h0 PARTITION OF h FOR VALUES WITH (MODULUS 2, REMAINDER 0)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "CREATE TABLE h1 PARTITION OF h FOR VALUES WITH (MODULUS 2, REMAINDER 1)",
            &[],
        )
        .unwrap();
    for id in 1..=20 {
        session
            .execute(&format!("INSERT INTO h VALUES ({id}, 'v{id}')"), &[])
            .unwrap();
    }
    // 所有行都在父表可见，且被分到两个子表里（数量守恒）。
    assert_eq!(
        column(&mut session, "SELECT id FROM h ORDER BY id", 0).len(),
        20
    );
    let child_total: i64 = ["h0", "h1"]
        .iter()
        .map(|child| {
            column(&mut session, &format!("SELECT count(*) FROM {child}"), 0)[0]
                .parse::<i64>()
                .unwrap()
        })
        .sum();
    assert_eq!(child_total, 20);
    // 边界信息进目录。
    assert_eq!(
        rows(
            &mut session,
            "SELECT pg_get_expr(c.relpartbound, c.oid) FROM pg_class c WHERE relname = 'h0'"
        ),
        vec![vec!["FOR VALUES WITH (MODULUS 2, REMAINDER 0)"]]
    );
    // 非法的 MODULUS/REMAINDER 组合。
    assert_eq!(
        code(
            &mut session,
            "CREATE TABLE h2 PARTITION OF h FOR VALUES WITH (MODULUS 2, REMAINDER 2)"
        ),
        "22023"
    );
}

#[test]
fn default_partition_catches_unmatched_rows() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE r (id BIGINT, PRIMARY KEY (id)) PARTITION BY RANGE (id)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "CREATE TABLE r1 PARTITION OF r FOR VALUES FROM (0) TO (10)",
            &[],
        )
        .unwrap();
    session
        .execute("CREATE TABLE rdef PARTITION OF r DEFAULT", &[])
        .unwrap();
    session
        .execute("INSERT INTO r VALUES (5), (50), (999), (-1)", &[])
        .unwrap();
    assert_eq!(
        column(&mut session, "SELECT id FROM r ORDER BY id", 0),
        ["-1", "5", "50", "999"]
    );
    assert_eq!(column(&mut session, "SELECT count(*) FROM r1", 0), ["1"]);
    assert_eq!(column(&mut session, "SELECT count(*) FROM rdef", 0), ["3"]);
    // 裁剪必须保留 DEFAULT 分区：id=50 只能落在 rdef。
    assert_eq!(
        rows(&mut session, "SELECT id FROM r WHERE id = 50"),
        vec![vec!["50"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT id FROM r WHERE id = 5"),
        vec![vec!["5"]]
    );
    assert_eq!(
        rows(
            &mut session,
            "SELECT pg_get_expr(c.relpartbound, c.oid) FROM pg_class c WHERE relname = 'rdef'"
        ),
        vec![vec!["DEFAULT"]]
    );
    // LIST 的 DEFAULT 分区。
    session
        .execute(
            "CREATE TABLE l (region TEXT, id BIGINT, PRIMARY KEY (id)) PARTITION BY LIST (region)",
            &[],
        )
        .unwrap();
    session
        .execute("CREATE TABLE l_eu PARTITION OF l FOR VALUES IN ('eu')", &[])
        .unwrap();
    session
        .execute("CREATE TABLE l_def PARTITION OF l DEFAULT", &[])
        .unwrap();
    session
        .execute("INSERT INTO l VALUES ('eu',1),('us',2)", &[])
        .unwrap();
    assert_eq!(column(&mut session, "SELECT count(*) FROM l_def", 0), ["1"]);
}

/// 8 种表锁模式按 PostgreSQL 冲突矩阵互斥（`NOWAIT` 让判定即时）。
#[test]
fn table_lock_modes_follow_pg_conflict_matrix() {
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();

    // (持有者模式, 请求者模式, 是否冲突)
    let cases = [
        ("ACCESS SHARE", "ACCESS SHARE", false),
        ("ACCESS SHARE", "ACCESS EXCLUSIVE", true),
        ("ROW SHARE", "ROW SHARE", false),
        ("ROW SHARE", "EXCLUSIVE", true),
        ("ROW EXCLUSIVE", "SHARE", true),
        ("ROW EXCLUSIVE", "ROW EXCLUSIVE", false),
        ("SHARE UPDATE EXCLUSIVE", "SHARE UPDATE EXCLUSIVE", true),
        // PG：RowExclusive 与 ShareUpdateExclusive 不冲突。
        ("SHARE UPDATE EXCLUSIVE", "ROW EXCLUSIVE", false),
        ("SHARE", "ACCESS SHARE", false),
        ("SHARE", "ROW EXCLUSIVE", true),
        ("SHARE ROW EXCLUSIVE", "SHARE", true),
        ("SHARE ROW EXCLUSIVE", "ACCESS SHARE", false),
        ("EXCLUSIVE", "ROW SHARE", true),
        ("EXCLUSIVE", "ACCESS SHARE", false),
        ("ACCESS EXCLUSIVE", "ACCESS SHARE", true),
        ("ACCESS EXCLUSIVE", "ACCESS EXCLUSIVE", true),
    ];
    for (held, requested, conflicts) in cases {
        let mut holder = database.connect();
        holder.execute("BEGIN", &[]).unwrap();
        holder
            .execute(&format!("LOCK TABLE t IN {held} MODE"), &[])
            .unwrap();
        let mut requester = database.connect();
        requester.execute("BEGIN", &[]).unwrap();
        let result = requester.execute(&format!("LOCK TABLE t IN {requested} MODE NOWAIT"), &[]);
        let blocked = result
            .as_ref()
            .err()
            .map(|error| error.sqlstate().to_string())
            .unwrap_or_default();
        if conflicts {
            assert_eq!(blocked, "55P03", "held={held} requested={requested}");
        } else {
            assert!(
                result.is_ok(),
                "held={held} requested={requested} should not conflict: {blocked}"
            );
        }
        let _ = requester.execute("ROLLBACK", &[]);
        holder.execute("COMMIT", &[]).unwrap();
    }
}
