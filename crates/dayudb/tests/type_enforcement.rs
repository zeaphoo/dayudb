//! 声明类型约束：`VARCHAR(n)`/`CHAR(n)`/`SMALLINT`/`INTEGER`/`REAL`/`NUMERIC(p,s)`。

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
fn varchar_enforces_length() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v VARCHAR(5))", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'abcde')", &[])
        .unwrap();
    let error = session
        .execute("INSERT INTO t VALUES (2, 'abcdef')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22001");
    // 多字节字符按字符计数。
    session
        .execute("INSERT INTO t VALUES (3, '字字字字字')", &[])
        .unwrap();
    let error = session
        .execute("INSERT INTO t VALUES (4, '字字字字字字')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22001");
    let error = session
        .execute("UPDATE t SET v = 'abcdef' WHERE id = 1", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22001");
    assert_eq!(value(&mut session, "SELECT count(*) FROM t"), "2");
}

#[test]
fn char_trims_trailing_spaces() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, c CHAR(3))", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'ab  ')", &[])
        .unwrap();
    assert_eq!(value(&mut session, "SELECT c FROM t"), "ab");
    assert_eq!(value(&mut session, "SELECT length(c) FROM t"), "2");
    assert_eq!(
        value(&mut session, "SELECT count(*) FROM t WHERE c = 'ab'"),
        "1"
    );
    let error = session
        .execute("INSERT INTO t VALUES (2, 'abcd')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22001");
}

#[test]
fn smallint_and_integer_ranges() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, s SMALLINT, i INTEGER)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 32767, 2147483647)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (2, -32768, -2147483648)", &[])
        .unwrap();
    let error = session
        .execute("INSERT INTO t VALUES (3, 32768, 0)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
    let error = session
        .execute("INSERT INTO t VALUES (4, 0, 2147483648)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
    let error = session
        .execute("INSERT INTO t VALUES (5, -32769, 0)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
}

#[test]
fn real_and_numeric_ranges() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, r REAL, n NUMERIC(4,2))",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 1.5, 12.345)", &[])
        .unwrap();
    assert_eq!(value(&mut session, "SELECT n FROM t"), "12.35");
    let error = session
        .execute("INSERT INTO t VALUES (2, 1e300, 0)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
    let error = session
        .execute("INSERT INTO t VALUES (3, 0, 123.45)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
}

#[test]
fn cast_truncates_and_checks_range() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(
        value(&mut session, "SELECT CAST('abcdef' AS VARCHAR(3))"),
        "abc"
    );
    assert_eq!(
        value(&mut session, "SELECT CAST('abcdef' AS CHAR(4))"),
        "abcd"
    );
    assert_eq!(
        value(&mut session, "SELECT CAST('1.239' AS NUMERIC(4,2))"),
        "1.24"
    );
    let error = session
        .execute("SELECT CAST(40000 AS SMALLINT)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
    let error = session
        .execute("SELECT CAST(2147483648 AS INTEGER)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
    let error = session
        .execute("SELECT CAST(1234.5 AS NUMERIC(4,1))", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
}

#[test]
fn insert_select_style_literals_still_work() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, v VARCHAR(10), s SMALLINT)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'hello', 12)", &[])
        .unwrap();
    let result = session.execute("SELECT v, s FROM t", &[]).unwrap();
    assert_eq!(result.rows[0][0].format(), "hello");
    assert_eq!(result.rows[0][1].format(), "12");
}
