//! 排序与窗口函数的语义回归：`NULLS FIRST/LAST`、`DISTINCT ON`、窗口函数。
//!
//! 期望值按 PostgreSQL 行为书写（ASC 默认 NULLS LAST，DESC 默认 NULLS FIRST）。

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

fn one(session: &mut Session, sql: &str) -> String {
    rows(session, sql)[0][0].clone()
}

fn error_code(session: &mut Session, sql: &str) -> String {
    session
        .execute(sql, &[])
        .err()
        .map(|error| error.sqlstate().to_string())
        .unwrap_or_default()
}

fn setup() -> (tempfile::TempDir, Database, Session) {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE e (id BIGINT PRIMARY KEY, dept TEXT, sal BIGINT)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "INSERT INTO e VALUES (1,'a',10),(2,'a',20),(3,'b',5),(4,'b',30),(5,'c',NULL)",
            &[],
        )
        .unwrap();
    (dir, database, session)
}

// ---------------------------------------------------------------------------
// NULLS FIRST/LAST
// ---------------------------------------------------------------------------

#[test]
fn order_by_null_defaults_match_postgres() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1,2),(2,NULL),(3,1)", &[])
        .unwrap();

    let ids = |session: &mut Session, sql: &str| -> Vec<String> {
        rows(session, sql)
            .into_iter()
            .map(|row| row[0].clone())
            .collect()
    };
    // ASC → NULLS LAST
    assert_eq!(
        ids(&mut session, "SELECT id FROM t ORDER BY v"),
        ["3", "1", "2"]
    );
    // DESC → NULLS FIRST
    assert_eq!(
        ids(&mut session, "SELECT id FROM t ORDER BY v DESC"),
        ["2", "1", "3"]
    );
    assert_eq!(
        ids(&mut session, "SELECT id FROM t ORDER BY v NULLS FIRST"),
        ["2", "3", "1"]
    );
    assert_eq!(
        ids(&mut session, "SELECT id FROM t ORDER BY v DESC NULLS LAST"),
        ["1", "3", "2"]
    );
    // 多列时 NULL 顺序只影响该列。
    assert_eq!(
        ids(
            &mut session,
            "SELECT id FROM t ORDER BY v ASC NULLS FIRST, id DESC"
        )
        .len(),
        3
    );
}

#[test]
fn order_by_nulls_in_aggregate_and_set_operations() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        one(
            &mut session,
            "SELECT string_agg(id::text, ',' ORDER BY sal) FROM e WHERE dept = 'a'"
        ),
        "1,2"
    );
    let union = rows(
        &mut session,
        "SELECT sal FROM e WHERE dept = 'a' UNION ALL SELECT sal FROM e WHERE dept = 'c' ORDER BY sal",
    );
    assert_eq!(union[0][0], "10");
    assert_eq!(union[1][0], "20");
    assert_eq!(union[2][0], "NULL");
    assert!(error_code(&mut session, "CREATE INDEX i ON e (sal NULLS FIRST)") == "0A000");
}

// ---------------------------------------------------------------------------
// DISTINCT ON
// ---------------------------------------------------------------------------

#[test]
fn distinct_on_keeps_first_row_per_key() {
    let (_dir, _database, mut session) = setup();
    // ORDER BY 把每组最高工资排在最前。
    assert_eq!(
        rows(
            &mut session,
            "SELECT DISTINCT ON (dept) dept, sal FROM e ORDER BY dept, sal DESC"
        ),
        vec![vec!["a", "20"], vec!["b", "30"], vec!["c", "NULL"],]
    );
    // 反过来保留最低工资。
    assert_eq!(
        rows(
            &mut session,
            "SELECT DISTINCT ON (dept) dept, sal FROM e ORDER BY dept, sal"
        ),
        vec![vec!["a", "10"], vec!["b", "5"], vec!["c", "NULL"],]
    );
    // 位置序号引用输出列。
    assert_eq!(
        rows(
            &mut session,
            "SELECT DISTINCT ON (1) dept, sal FROM e ORDER BY 1, sal DESC"
        )
        .len(),
        3
    );
}

#[test]
fn distinct_on_requires_leading_order_by() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        error_code(
            &mut session,
            "SELECT DISTINCT ON (dept) dept, sal FROM e ORDER BY sal, dept"
        ),
        "42P10"
    );
    // 没有 ORDER BY 时 PostgreSQL 允许（结果不确定），这里只校验不报错。
    assert_eq!(
        rows(&mut session, "SELECT DISTINCT ON (dept) dept FROM e").len(),
        3
    );
    // 聚合 + DISTINCT ON。
    assert_eq!(
        rows(
            &mut session,
            "SELECT DISTINCT ON (dept) dept, count(*) FROM e GROUP BY dept ORDER BY dept"
        ),
        vec![vec!["a", "2"], vec!["b", "2"], vec!["c", "1"]]
    );
}

// ---------------------------------------------------------------------------
// 窗口函数
// ---------------------------------------------------------------------------

#[test]
fn window_row_number_rank_dense_rank() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        rows(
            &mut session,
            "SELECT id, sal, row_number() OVER (PARTITION BY dept ORDER BY sal DESC) FROM e ORDER BY id"
        ),
        vec![
            vec!["1", "10", "2"],
            vec!["2", "20", "1"],
            vec!["3", "5", "2"],
            vec!["4", "30", "1"],
            vec!["5", "NULL", "1"],
        ]
    );
    // rank 相同值共享名次，dense_rank 不跳号。
    session
        .execute("CREATE TABLE r (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO r VALUES (1,10),(2,10),(3,20)", &[])
        .unwrap();
    assert_eq!(
        rows(
            &mut session,
            "SELECT v, rank() OVER (ORDER BY v), dense_rank() OVER (ORDER BY v) FROM r ORDER BY v, id"
        ),
        vec![
            vec!["10", "1", "1"],
            vec!["10", "1", "1"],
            vec!["20", "3", "2"],
        ]
    );
}

#[test]
fn window_aggregates_partition_and_running_frame() {
    let (_dir, _database, mut session) = setup();
    // 无 ORDER BY：整个分区。
    assert_eq!(
        rows(
            &mut session,
            "SELECT id, sum(sal) OVER (PARTITION BY dept) FROM e ORDER BY id"
        ),
        vec![
            vec!["1", "30"],
            vec!["2", "30"],
            vec!["3", "35"],
            vec!["4", "35"],
            vec!["5", "NULL"],
        ]
    );
    // 有 ORDER BY：默认 RANGE UNBOUNDED PRECEDING .. CURRENT ROW（累计）。
    assert_eq!(
        rows(
            &mut session,
            "SELECT id, sum(sal) OVER (PARTITION BY dept ORDER BY sal) FROM e ORDER BY id"
        ),
        vec![
            vec!["1", "10"],
            vec!["2", "30"],
            vec!["3", "5"],
            vec!["4", "35"],
            vec!["5", "NULL"],
        ]
    );
    // OVER ()：整表；count(*) 与聚合函数混用。
    assert_eq!(
        rows(
            &mut session,
            "SELECT id, count(*) OVER (), min(sal) OVER (), max(sal) OVER () FROM e ORDER BY id LIMIT 1"
        ),
        vec![vec!["1", "5", "5", "30"]]
    );
    // 分区内的 min/max。
    assert_eq!(
        rows(
            &mut session,
            "SELECT min(sal) OVER (PARTITION BY dept), max(sal) OVER (PARTITION BY dept) FROM e WHERE dept = 'a' ORDER BY id"
        ),
        vec![vec!["10", "20"], vec!["10", "20"]]
    );
}

#[test]
fn window_types_and_column_names() {
    let (_dir, _database, mut session) = setup();
    let result = session
        .query(
            "SELECT row_number() OVER () AS rn, count(*) OVER () FROM e LIMIT 1",
            &[],
        )
        .unwrap();
    assert_eq!(result.columns[0].name, "rn");
    assert_eq!(result.columns[1].name, "count");
    // 未命名窗口表达式的输出列名是函数名，不是内部隐藏列名。
    let result = session
        .query(
            "SELECT sum(sal) OVER (PARTITION BY dept) FROM e LIMIT 1",
            &[],
        )
        .unwrap();
    assert_eq!(result.columns[0].name, "sum");
}

#[test]
fn window_star_does_not_leak_hidden_columns() {
    let (_dir, _database, mut session) = setup();
    let result = session
        .query(
            "SELECT *, row_number() OVER () AS rn FROM e ORDER BY id LIMIT 1",
            &[],
        )
        .unwrap();
    assert_eq!(result.columns.len(), 4);
    assert_eq!(
        result
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect::<Vec<_>>(),
        vec!["id", "dept", "sal", "rn"]
    );
}

#[test]
fn window_errors_are_explicit() {
    let (_dir, _database, mut session) = setup();
    // RANGE 偏移帧要求单个数值 ORDER BY 键（帧子句本身已支持，见 window_frames.rs）
    assert_eq!(
        error_code(
            &mut session,
            "SELECT sum(sal) OVER (ORDER BY id, dept RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) FROM e"
        ),
        "0A000"
    );
    // 窗口套聚合
    assert_eq!(
        error_code(
            &mut session,
            "SELECT rank() OVER (ORDER BY sum(sal)) FROM e GROUP BY dept"
        ),
        "0A000"
    );
    // WHERE / GROUP BY / HAVING / UPDATE / DELETE 禁止窗口函数
    for sql in [
        "SELECT id FROM e WHERE row_number() OVER () = 1",
        "SELECT id FROM e GROUP BY row_number() OVER ()",
        "SELECT id FROM e GROUP BY id HAVING row_number() OVER () = 1",
        "UPDATE e SET sal = 1 WHERE row_number() OVER () = 1",
        "DELETE FROM e WHERE row_number() OVER () = 1",
    ] {
        assert_eq!(error_code(&mut session, sql), "42P20", "{sql}");
    }
    // 没有 OVER 的窗口函数
    assert_eq!(
        error_code(&mut session, "SELECT row_number() FROM e"),
        "42P20"
    );
    // 不存在的窗口函数
    assert_eq!(
        error_code(&mut session, "SELECT lag(sal) OVER (ORDER BY id) FROM e"),
        "42883"
    );
}

#[test]
fn window_with_order_by_alias_and_limit() {
    let (_dir, _database, mut session) = setup();
    // 窗口在 LIMIT 之前算完：取前 2 行时 count(*) OVER () 仍是 5。
    assert_eq!(
        rows(
            &mut session,
            "SELECT id, count(*) OVER () AS total FROM e ORDER BY id LIMIT 2"
        ),
        vec![vec!["1", "5"], vec!["2", "5"]]
    );
}

// ---------------------------------------------------------------------------
// LATERAL
// ---------------------------------------------------------------------------

#[test]
fn lateral_correlates_with_left_rows() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE u (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE o (id BIGINT PRIMARY KEY, uid BIGINT, amount BIGINT)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO u VALUES (1,'a'),(2,'b'),(3,'c')", &[])
        .unwrap();
    session
        .execute("INSERT INTO o VALUES (1,1,10),(2,1,20),(3,3,5)", &[])
        .unwrap();

    // 交叉连接 + 每行一个聚合子查询。
    assert_eq!(
        rows(
            &mut session,
            "SELECT u.name, x.total FROM u, LATERAL (SELECT sum(amount) AS total FROM o WHERE o.uid = u.id) x ORDER BY u.id"
        ),
        vec![
            vec!["a", "30"],
            vec!["b", "NULL"],
            vec!["c", "5"],
        ]
    );
    // LEFT JOIN LATERAL 保留左侧行。
    assert_eq!(
        rows(
            &mut session,
            "SELECT u.name, x.total FROM u LEFT JOIN LATERAL (SELECT sum(amount) AS total FROM o WHERE o.uid = u.id) x ON true ORDER BY u.id"
        ),
        vec![
            vec!["a", "30"],
            vec!["b", "NULL"],
            vec!["c", "5"],
        ]
    );
    // 子查询里可以直接引用左侧列（含 ORDER BY/LIMIT）。
    assert_eq!(
        rows(
            &mut session,
            "SELECT u.name, x.id FROM u, LATERAL (SELECT id FROM o WHERE o.uid = u.id ORDER BY id LIMIT 1) x ORDER BY u.id"
        ),
        vec![vec!["a", "1"], vec!["c", "3"]]
    );
    // LATERAL 函数。
    assert_eq!(
        rows(
            &mut session,
            "SELECT u.name, g FROM u, LATERAL generate_series(1, u.id) g ORDER BY u.id, g"
        ),
        vec![
            vec!["a", "1"],
            vec!["b", "1"],
            vec!["b", "2"],
            vec!["c", "1"],
            vec!["c", "2"],
            vec!["c", "3"],
        ]
    );
}

#[test]
fn lateral_errors_are_explicit() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE u (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("INSERT INTO u VALUES (1)", &[]).unwrap();
    // LATERAL 只能跟子查询或函数。
    assert_eq!(
        error_code(&mut session, "SELECT * FROM u, LATERAL u"),
        "42601"
    );
    // 非 LATERAL 的相关引用必须报错，不能悄悄返回空集。
    assert_eq!(
        error_code(
            &mut session,
            "SELECT * FROM u, (SELECT 1 FROM u AS v WHERE v.id = u.id) x"
        ),
        // PG 同样报 42P01（invalid reference to FROM-clause entry）。
        "42P01"
    );
}
