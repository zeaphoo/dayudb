//! `type 'literal'`、EXPLAIN 选项、getdatabaseencoding、UNLOGGED。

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
fn typed_literals() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(value(&mut session, "SELECT bool 't'"), "t");
    assert_eq!(value(&mut session, "SELECT boolean 'false'"), "f");
    assert_eq!(value(&mut session, "SELECT int2 '12'"), "12");
    assert_eq!(value(&mut session, "SELECT int4 '12'"), "12");
    assert_eq!(value(&mut session, "SELECT int8 '12'"), "12");
    assert_eq!(value(&mut session, "SELECT float4 '1.5'"), "1.5");
    assert_eq!(value(&mut session, "SELECT numeric '1.50'"), "1.50");
    assert_eq!(value(&mut session, "SELECT text 'abc'"), "abc");
    assert_eq!(value(&mut session, "SELECT varchar 'abc'"), "abc");
    assert_eq!(value(&mut session, "SELECT char 'a'"), "a");
    assert_eq!(value(&mut session, "SELECT varchar(3) 'abcdef'"), "abc");
    assert_eq!(value(&mut session, "SELECT double precision '1.5'"), "1.5");
    let error = session.execute("SELECT int2 '100000'", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
}

#[test]
fn explain_options() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let plan = session
        .execute("EXPLAIN (COSTS OFF) SELECT 1", &[])
        .unwrap()
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!plan.contains("cost="), "plan: {plan}");
    assert!(plan.contains("Project"));

    session
        .execute("EXPLAIN (ANALYZE, COSTS OFF) SELECT 1", &[])
        .unwrap();
    session
        .execute("EXPLAIN (BUFFERS, COSTS OFF) SELECT 1", &[])
        .unwrap();
    let error = session
        .execute("EXPLAIN (NONSENSE) SELECT 1", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
    let error = session
        .execute("EXPLAIN (VERBOSE, COSTS OFF) SELECT 1", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
}

#[test]
fn getdatabaseencoding_and_unlogged() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(value(&mut session, "SELECT getdatabaseencoding()"), "UTF8");
    session
        .execute(
            "CREATE UNLOGGED TABLE u (id BIGINT PRIMARY KEY, v TEXT)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO u VALUES (1, 'a')", &[])
        .unwrap();
    assert_eq!(value(&mut session, "SELECT v FROM u"), "a");
}
