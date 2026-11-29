//! `INSERT ... SELECT`：物化源、列映射、identity/ON CONFLICT/RETURNING 组合。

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
fn insert_select_copies_rows() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE src (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE TABLE dst (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO src VALUES (1, 'a'), (2, 'b')", &[])
        .unwrap();
    session
        .execute("INSERT INTO dst (id, name) SELECT id, name FROM src", &[])
        .unwrap();
    assert_eq!(value(&mut session, "SELECT count(*) FROM dst"), "2");
    assert_eq!(
        value(&mut session, "SELECT name FROM dst WHERE id = 2"),
        "b"
    );
}

#[test]
fn insert_select_fills_defaults_for_missing_columns() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE src (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE dst (id BIGINT PRIMARY KEY, a BIGINT, b TEXT DEFAULT 'd')",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO src VALUES (1), (2)", &[])
        .unwrap();
    session
        .execute("INSERT INTO dst (id, a) SELECT id, id * 10 FROM src", &[])
        .unwrap();
    assert_eq!(value(&mut session, "SELECT b FROM dst WHERE id = 2"), "d");
    assert_eq!(value(&mut session, "SELECT a FROM dst WHERE id = 2"), "20");
}

#[test]
fn insert_select_column_count_mismatch() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE src (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE dst (id BIGINT PRIMARY KEY, a BIGINT, b BIGINT)",
            &[],
        )
        .unwrap();
    session.execute("INSERT INTO src VALUES (1)", &[]).unwrap();
    let error = session
        .execute("INSERT INTO dst (id, a, b) SELECT id FROM src", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
    assert_eq!(value(&mut session, "SELECT count(*) FROM dst"), "0");
}

#[test]
fn insert_select_materializes_self_reference() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'a'), (2, 'b')", &[])
        .unwrap();
    session
        .execute("INSERT INTO t SELECT id + 100, name FROM t", &[])
        .unwrap();
    assert_eq!(value(&mut session, "SELECT count(*) FROM t"), "4");
}

#[test]
fn insert_select_respects_identity_rules() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE src (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE dst (id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, v BIGINT)",
            &[],
        )
        .unwrap();
    session.execute("INSERT INTO src VALUES (5)", &[]).unwrap();
    let error = session
        .execute("INSERT INTO dst (id, v) SELECT id, id FROM src", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "428C9");
    session
        .execute(
            "INSERT INTO dst (id, v) OVERRIDING SYSTEM VALUE SELECT id, id FROM src",
            &[],
        )
        .unwrap();
    assert_eq!(value(&mut session, "SELECT id FROM dst"), "5");
}

#[test]
fn insert_select_with_on_conflict_and_returning() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE src (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE TABLE dst (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO src VALUES (1, 'a'), (2, 'b')", &[])
        .unwrap();
    session
        .execute("INSERT INTO dst VALUES (2, 'old')", &[])
        .unwrap();
    let result = session
        .execute(
            "INSERT INTO dst (id, name) SELECT id, name FROM src \
             ON CONFLICT (id) DO NOTHING RETURNING id",
            &[],
        )
        .unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][0].format(), "1");
    assert_eq!(
        value(&mut session, "SELECT name FROM dst WHERE id = 2"),
        "old"
    );
}
