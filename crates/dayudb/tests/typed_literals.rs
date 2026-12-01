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

#[test]
fn is_true_false_and_bases() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(value(&mut session, "SELECT true IS TRUE"), "t");
    assert_eq!(value(&mut session, "SELECT NULL IS TRUE"), "f");
    assert_eq!(value(&mut session, "SELECT NULL IS NOT TRUE"), "t");
    assert_eq!(value(&mut session, "SELECT NULL IS FALSE"), "f");
    assert_eq!(value(&mut session, "SELECT false IS NOT TRUE"), "t");
    assert_eq!(value(&mut session, "SELECT 0b1010"), "10");
    assert_eq!(value(&mut session, "SELECT 0o17"), "15");
    assert_eq!(value(&mut session, "SELECT 0x1f"), "31");

    session
        .execute("CREATE TABLE b (id BIGINT PRIMARY KEY, f BOOLEAN)", &[])
        .unwrap();
    session
        .execute("INSERT INTO b VALUES (1, TRUE), (2, FALSE), (3, NULL)", &[])
        .unwrap();
    assert_eq!(
        value(&mut session, "SELECT count(*) FROM b WHERE f IS TRUE"),
        "1"
    );
    assert_eq!(
        value(&mut session, "SELECT count(*) FROM b WHERE f IS NOT TRUE"),
        "2"
    );
    session.execute("VACUUM b", &[]).unwrap();
    session.execute("VACUUM (ANALYZE) b", &[]).unwrap();
    let error = session
        .execute("CREATE TABLE c (id BIGINT PRIMARY KEY) INHERITS (b)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
}

#[test]
fn integer_bases_and_input_validity() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(value(&mut session, "SELECT int2 '0b100101'"), "37");
    assert_eq!(value(&mut session, "SELECT int2 '0o273'"), "187");
    assert_eq!(value(&mut session, "SELECT int2 '0x42F'"), "1071");
    let error = session
        .execute("SELECT int2 '0b1000000000000000'", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
    assert_eq!(
        value(&mut session, "SELECT pg_input_is_valid('12', 'int2')"),
        "t"
    );
    assert_eq!(
        value(&mut session, "SELECT pg_input_is_valid('100000', 'int2')"),
        "f"
    );
    assert_eq!(
        value(&mut session, "SELECT pg_input_is_valid('abc', 'boolean')"),
        "f"
    );
}
