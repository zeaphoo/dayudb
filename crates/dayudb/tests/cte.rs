//! 非递归 CTE：改写成派生表，每次引用重新执行。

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

fn value(session: &mut Session, sql: &str) -> String {
    session.execute(sql, &[]).unwrap().rows[0][0].format()
}

#[test]
fn simple_cte_and_column_aliases() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(
        value(&mut session, "WITH c AS (SELECT 1 AS x) SELECT * FROM c"),
        "1"
    );
    assert_eq!(
        value(&mut session, "WITH c(a) AS (SELECT 2) SELECT a FROM c"),
        "2"
    );
}

#[test]
fn chained_ctes() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(
        value(
            &mut session,
            "WITH a AS (SELECT 1 AS x), b AS (SELECT x + 1 AS y FROM a) SELECT y FROM b"
        ),
        "2"
    );
}

#[test]
fn cte_can_be_referenced_multiple_times() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let result = session
        .execute(
            "WITH c AS (SELECT 1 AS x) SELECT a.x, b.x FROM c a, c b",
            &[],
        )
        .unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][0].format(), "1");
    assert_eq!(result.rows[0][1].format(), "1");
}

#[test]
fn cte_works_inside_derived_table_and_aggregates() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 10), (2, 20), (3, 20)", &[])
        .unwrap();
    assert_eq!(
        value(
            &mut session,
            "WITH big AS (SELECT v FROM t WHERE v >= 20) SELECT count(*) FROM big"
        ),
        "2"
    );
    assert_eq!(
        value(
            &mut session,
            "SELECT sum(x) FROM (WITH c AS (SELECT 3 AS x) SELECT x FROM c) d"
        ),
        "3"
    );
}

#[test]
fn recursive_without_self_reference_is_a_normal_cte() {
    let (_dir, database) = open();
    let mut session = database.connect();
    // `WITH RECURSIVE` 里不自引用的 CTE 按普通 CTE 处理（PG 行为）。
    let result = session
        .execute(
            "WITH RECURSIVE c AS (SELECT 1 UNION ALL SELECT 2) SELECT * FROM c",
            &[],
        )
        .unwrap();
    assert_eq!(result.rows.len(), 2);
    // MATERIALIZED 提示仍然不支持。
    let error = session
        .execute("WITH c AS MATERIALIZED (SELECT 1) SELECT * FROM c", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
}

#[test]
fn self_reference_is_rejected() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let error = session
        .execute("WITH c AS (SELECT * FROM c) SELECT * FROM c", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42P01");
}

#[test]
fn column_list_mismatch() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let error = session
        .execute("WITH c(a, b) AS (SELECT 1) SELECT * FROM c", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
}
