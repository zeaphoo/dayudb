//! `BETWEEN` / `ILIKE` / `||` 等高频语法。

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
fn between_and_not_between() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(value(&mut session, "SELECT 5 BETWEEN 1 AND 10"), "t");
    assert_eq!(value(&mut session, "SELECT 10 BETWEEN 1 AND 10"), "t");
    assert_eq!(value(&mut session, "SELECT 11 BETWEEN 1 AND 10"), "f");
    assert_eq!(value(&mut session, "SELECT 11 NOT BETWEEN 1 AND 10"), "t");
    assert_eq!(
        value(&mut session, "SELECT 5 BETWEEN SYMMETRIC 10 AND 1"),
        "t"
    );
}

#[test]
fn between_in_where_and_index_column() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 10), (2, 20), (3, 30)", &[])
        .unwrap();
    assert_eq!(
        value(
            &mut session,
            "SELECT count(*) FROM t WHERE v BETWEEN 15 AND 30"
        ),
        "2"
    );
}

#[test]
fn ilike_is_case_insensitive() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'Alice'), (2, 'bob')", &[])
        .unwrap();
    assert_eq!(
        value(
            &mut session,
            "SELECT count(*) FROM t WHERE name ILIKE 'al%'"
        ),
        "1"
    );
    assert_eq!(
        value(
            &mut session,
            "SELECT count(*) FROM t WHERE name NOT ILIKE '%o%'"
        ),
        "1"
    );
    assert_eq!(value(&mut session, "SELECT 'ABC' ILIKE 'abc'"), "t");
}

#[test]
fn concat_operator() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(value(&mut session, "SELECT 'a' || 'b'"), "ab");
    assert_eq!(value(&mut session, "SELECT 'a' || 'b' = 'ab'"), "t");
    assert_eq!(value(&mut session, "SELECT ('a' || NULL) IS NULL"), "t");
    let error = session.execute("SELECT 1 || 2", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42883");
}

#[test]
fn like_escape_is_rejected() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let error = session
        .execute("SELECT 'a%b' LIKE 'a\\%b' ESCAPE '\\'", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
}
