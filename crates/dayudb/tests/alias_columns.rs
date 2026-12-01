//! `FROM ... AS x(a, b)` 列别名。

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
fn derived_table_column_aliases() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let result = session
        .execute(
            "SELECT id, name FROM (VALUES (1, 'a'), (2, 'b')) AS t(id, name) WHERE id = 2",
            &[],
        )
        .unwrap();
    assert_eq!(result.columns[0].name, "id");
    assert_eq!(result.columns[1].name, "name");
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][1].format(), "b");
}

#[test]
fn table_and_subquery_alias_columns() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'a'), (2, 'b')", &[])
        .unwrap();
    let result = session
        .execute("SELECT k, val FROM t AS x(k, val) WHERE k = 1", &[])
        .unwrap();
    assert_eq!(result.columns[0].name, "k");
    assert_eq!(result.rows[0][1].format(), "a");

    let result = session
        .execute("SELECT y FROM (SELECT 7 AS n) AS s(y)", &[])
        .unwrap();
    assert_eq!(result.columns[0].name, "y");
    assert_eq!(result.rows[0][0].format(), "7");
}

#[test]
fn alias_column_count_mismatch() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let error = session
        .execute("SELECT * FROM (SELECT 1) AS t(a, b)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
}
