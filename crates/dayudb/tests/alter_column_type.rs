//! `ALTER TABLE ... ALTER COLUMN ... TYPE`：重写行、重建索引、失败回滚。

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
fn change_type_rewrites_rows_and_indexes() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v INTEGER)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 2), (2, 3)", &[])
        .unwrap();
    session
        .execute("CREATE UNIQUE INDEX v_idx ON t (v)", &[])
        .unwrap();

    session
        .execute("ALTER TABLE t ALTER COLUMN v TYPE BIGINT", &[])
        .unwrap();
    assert_eq!(
        value(
            &mut session,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = (SELECT oid FROM pg_class WHERE relname = 't') AND attname = 'v'"
        ),
        "bigint"
    );
    assert_eq!(
        value(&mut session, "SELECT count(*) FROM t WHERE v = 2"),
        "1"
    );
    let error = session
        .execute("INSERT INTO t VALUES (3, 2)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
}

#[test]
fn type_change_enforces_new_declaration() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'abcd')", &[])
        .unwrap();
    let error = session
        .execute("ALTER TABLE t ALTER COLUMN v TYPE VARCHAR(3)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22001");
    // 失败回滚：类型与数据保持不变。
    assert_eq!(
        value(
            &mut session,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = (SELECT oid FROM pg_class WHERE relname = 't') AND attname = 'v'"
        ),
        "text"
    );
    assert_eq!(value(&mut session, "SELECT v FROM t"), "abcd");
}

#[test]
fn primary_key_type_change_and_using_supported() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t ALTER COLUMN id TYPE TEXT", &[])
        .unwrap();
    session
        .execute(
            "ALTER TABLE t ALTER COLUMN v TYPE VARCHAR(10) USING v::VARCHAR(10)",
            &[],
        )
        .unwrap();
    assert_eq!(
        value(
            &mut session,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = (SELECT oid FROM pg_class WHERE relname = 't') AND attname = 'v'"
        ),
        "character varying(10)"
    );
}

#[test]
fn primary_key_type_change_rekeys_rows_and_indexes() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE INDEX t_name ON t (name)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'one'), (2, 'two')", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t ALTER COLUMN id TYPE TEXT", &[])
        .unwrap();
    assert_eq!(
        value(&mut session, "SELECT id FROM t WHERE name = 'two'"),
        "2"
    );
    assert_eq!(
        value(&mut session, "SELECT count(*) FROM t WHERE id = '1'"),
        "1"
    );
    session
        .execute("INSERT INTO t VALUES ('3', 'three')", &[])
        .unwrap();
    assert_eq!(value(&mut session, "SELECT count(*) FROM t"), "3");
}
