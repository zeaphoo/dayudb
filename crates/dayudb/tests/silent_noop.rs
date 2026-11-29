//! 静默无操作矩阵：每个“接受但无效果”的入口必须变成报错（见 docs/compatibility.md 8.8）。

use dayudb::{AuditMode, Database, Durability, Options};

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

#[test]
fn silent_entries_must_error() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();

    let cases: &[(&str, &str)] = &[
        // SET / schema（1.1、1.2）
        ("SET work_mem = '4MB'", "0A000"),
        ("SET no_such_param = 1", "42704"),
        ("SET server_version = '15'", "55P02"),
        ("SET LOCAL application_name = 'x'", "25P01"),
        ("SELECT * FROM other.t", "3F000"),
        ("CREATE TABLE other.t (id BIGINT PRIMARY KEY)", "3F000"),
        ("CREATE TABLE pg_catalog.x (id BIGINT PRIMARY KEY)", "42501"),
        // 被丢弃的 DDL/查询选项
        ("REFRESH MATERIALIZED VIEW CONCURRENTLY mv", "0A000"),
        ("SELECT 1 COLLATE \"de_DE\"", "0A000"),
        ("DECLARE c BINARY CURSOR FOR SELECT 1", "0A000"),
        ("EXPLAIN VERBOSE SELECT 1", "0A000"),
        ("ANALYZE VERBOSE", "0A000"),
        ("CREATE SEQUENCE s AS INTEGER", "0A000"),
        ("PREPARE p (INT) AS SELECT 1", "0A000"),
        // 语法上不支持、必须报错而不是忽略
        (
            "CREATE TABLE w (id BIGINT PRIMARY KEY) WITH (fillfactor = 70)",
            "42601",
        ),
        ("CREATE UNLOGGED TABLE u (id BIGINT PRIMARY KEY)", "42601"),
        ("TRUNCATE t RESTART IDENTITY", "42601"),
        ("SELECT * FROM t FOR UPDATE NOWAIT", "42601"),
        ("SET TRANSACTION READ ONLY", "42601"),
    ];
    for (sql, expected) in cases {
        match session.execute(sql, &[]) {
            Ok(_) => panic!("expected error for {sql}, got success"),
            Err(error) => assert_eq!(error.sqlstate(), *expected, "statement: {sql}"),
        }
    }
}
