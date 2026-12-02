//! 数组列（`TEXT[]`/`INT[]`/`BIGINT[]`/`BOOLEAN[]`/`DOUBLE PRECISION[]`）。
//!
//! 契约见 `openspec/changes/2026-12-04-array-columns/design.md` 与
//! `docs/sql-surface.md`。表示是 PG 数组文本字面量 `{a,"b,c",NULL}`。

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

fn setup() -> (tempfile::TempDir, Database, Session) {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE a (id BIGINT PRIMARY KEY, tags TEXT[], nums INT[], bigs BIGINT[], flags BOOLEAN[], scores FLOAT8[])",
            &[],
        )
        .unwrap();
    session
        .execute(
            "INSERT INTO a VALUES (1, '{x,y}', '{1,2,3}', '{10,20}', '{t,f}', '{1.5,2}')",
            &[],
        )
        .unwrap();
    (dir, database, session)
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

#[test]
fn array_columns_round_trip() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        rows(&mut session, "SELECT * FROM a"),
        vec![vec![
            "1",
            "{x,y}",
            "{1,2,3}",
            "{10,20}",
            "{t,f}",
            "{1.5,2.0}",
        ]]
    );
    // ARRAY[...] 构造器写入，按列类型规范化。
    session
        .execute(
            "INSERT INTO a VALUES (2, ARRAY['p','q r'], ARRAY[7,8], ARRAY[9000000000], ARRAY[true], ARRAY[0.5])",
            &[],
        )
        .unwrap();
    assert_eq!(
        rows(&mut session, "SELECT tags, nums, bigs FROM a WHERE id = 2"),
        vec![vec!["{p,\"q r\"}", "{7,8}", "{9000000000}"]]
    );
    // 空数组与 NULL。
    session
        .execute("INSERT INTO a (id, tags, nums) VALUES (3, '{}', NULL)", &[])
        .unwrap();
    assert_eq!(one(&mut session, "SELECT tags FROM a WHERE id = 3"), "{}");
    assert_eq!(one(&mut session, "SELECT nums FROM a WHERE id = 3"), "NULL");
}

#[test]
fn array_columns_validate_elements() {
    let (_dir, _database, mut session) = setup();
    // 元素解析失败 → 22P02
    assert_eq!(
        error_code(&mut session, "INSERT INTO a (id, nums) VALUES (4, '{1,x}')"),
        "22P02"
    );
    // int4 越界 → 22003
    assert_eq!(
        error_code(
            &mut session,
            "INSERT INTO a (id, nums) VALUES (5, '{3000000000}')"
        ),
        "22003"
    );
    // 布尔元素
    assert_eq!(
        error_code(
            &mut session,
            "INSERT INTO a (id, flags) VALUES (6, '{maybe}')"
        ),
        "22P02"
    );
    // 类型不匹配的赋值
    assert_eq!(
        error_code(&mut session, "INSERT INTO a (id, nums) VALUES (7, 42)"),
        "42804"
    );
    // 不支持的元素类型 / 多维数组
    assert_eq!(
        error_code(
            &mut session,
            "CREATE TABLE bad1 (id BIGINT PRIMARY KEY, v NUMERIC(10,2)[])"
        ),
        "0A000"
    );
    assert_eq!(
        error_code(
            &mut session,
            "CREATE TABLE bad2 (id BIGINT PRIMARY KEY, v INT[][])"
        ),
        "0A000"
    );
    assert_eq!(
        error_code(
            &mut session,
            "CREATE TABLE bad3 (id BIGINT PRIMARY KEY, v SMALLINT[])"
        ),
        "0A000"
    );
}

#[test]
fn array_subscript_and_functions() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        rows(
            &mut session,
            "SELECT nums[1], nums[3], nums[9], tags[2] FROM a"
        ),
        vec![vec!["1", "3", "NULL", "y"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT nums[1+1] FROM a"),
        vec![vec!["2"]]
    );
    assert_eq!(
        rows(
            &mut session,
            "SELECT array_length(nums, 1), cardinality(tags), array_length(nums, 2) FROM a"
        ),
        vec![vec!["3", "2", "NULL"]]
    );
    assert_eq!(
        rows(
            &mut session,
            "SELECT array_append(nums, 4), array_prepend(0, nums), array_cat(tags, '{z}') FROM a"
        ),
        vec![vec!["{1,2,3,4}", "{0,1,2,3}", "{x,y,z}"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT array_to_string(tags, '-') FROM a"),
        vec![vec!["x-y"]]
    );
    // 元素按列类型转换
    assert_eq!(
        rows(&mut session, "SELECT array_append(nums, '5') FROM a"),
        vec![vec!["{1,2,3,5}"]]
    );
    // 函数结果可以写回数组列
    session
        .execute(
            "UPDATE a SET nums = array_append(nums, 99) WHERE id = 1",
            &[],
        )
        .unwrap();
    assert_eq!(
        one(&mut session, "SELECT nums FROM a WHERE id = 1"),
        "{1,2,3,99}"
    );
}

#[test]
fn array_membership_and_unnest() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        rows(&mut session, "SELECT id FROM a WHERE 2 = ANY(nums)"),
        vec![vec!["1"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT id FROM a WHERE 9 = ANY(nums)"),
        Vec::<Vec<String>>::new()
    );
    assert_eq!(
        rows(&mut session, "SELECT id FROM a WHERE 'x' = ANY(tags)"),
        vec![vec!["1"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT id FROM a WHERE 9 <> ALL(nums)"),
        vec![vec!["1"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT unnest(nums) FROM a ORDER BY 1"),
        vec![vec!["1"], vec!["2"], vec!["3"]]
    );
    // text[] 的元素不能被猜成数字
    session
        .execute("INSERT INTO a (id, tags) VALUES (2, '{1,2}')", &[])
        .unwrap();
    assert_eq!(
        rows(
            &mut session,
            "SELECT id FROM a WHERE '1' = ANY(tags) ORDER BY id"
        ),
        vec![vec!["2"]]
    );
}

#[test]
fn array_ordering_is_explicitly_unsupported() {
    let (_dir, _database, mut session) = setup();
    // 相等比较按规范字面量（等价于逐元素相等）。
    assert_eq!(
        rows(&mut session, "SELECT id FROM a WHERE nums = '{1,2,3}'"),
        vec![vec!["1"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT id FROM a WHERE nums <> '{1}'"),
        vec![vec!["1"]]
    );
    // 排序比较与 ORDER BY 明确报错，不返回错结果。
    assert_eq!(
        error_code(&mut session, "SELECT id FROM a WHERE nums < '{1,3}'"),
        "0A000"
    );
    assert_eq!(
        error_code(&mut session, "SELECT id FROM a ORDER BY nums"),
        "0A000"
    );
}

#[test]
fn array_columns_report_pg_metadata() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        rows(
            &mut session,
            "SELECT atttypid FROM pg_attribute WHERE attname IN ('tags','nums','bigs','flags','scores') ORDER BY attnum"
        ),
        vec![
            vec!["1009"],
            vec!["1007"],
            vec!["1016"],
            vec!["1000"],
            vec!["1022"],
        ]
    );
    // 输出列按声明类型上报 OID（文本模式仍是 `{...}` 字面量）。
    let result = session.query("SELECT nums FROM a", &[]).unwrap();
    assert_eq!(result.columns[0].declared.name.as_deref(), Some("int4[]"));
}

#[test]
fn array_columns_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let database = Database::open_with(
            dir.path(),
            Options {
                durability: Durability::Sync,
                max_txn_age: None,
                audit: AuditMode::Off,
            },
        )
        .unwrap();
        let mut session = database.connect();
        session
            .execute(
                "CREATE TABLE a (id BIGINT PRIMARY KEY, tags TEXT[], nums INT[])",
                &[],
            )
            .unwrap();
        session
            .execute("INSERT INTO a VALUES (1, '{x,\"y z\",NULL}', '{1,2}')", &[])
            .unwrap();
    }
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Sync,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    let mut session = database.connect();
    assert_eq!(
        rows(&mut session, "SELECT tags, nums FROM a"),
        vec![vec!["{x,\"y z\",NULL}", "{1,2}"]]
    );
    assert_eq!(one(&mut session, "SELECT tags[2] FROM a"), "y z");
}
