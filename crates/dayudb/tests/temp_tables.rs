//! `CREATE TEMP TABLE` 的会话隔离：建在会话私有 schema `pg_temp_<pid>` 里，
//! 其他会话不可见/不可访问，会话结束自动删除。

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

fn rows(session: &mut Session, sql: &str) -> Vec<Vec<String>> {
    session
        .query(sql, &[])
        .unwrap()
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn code(session: &mut Session, sql: &str) -> String {
    session
        .execute(sql, &[])
        .err()
        .map(|error| error.sqlstate().to_string())
        .unwrap_or_default()
}

#[test]
fn temp_tables_are_session_scoped() {
    let (_dir, database) = open();
    let mut first = database.connect();
    let mut second = database.connect();

    first
        .execute("CREATE TEMP TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    first
        .execute("INSERT INTO t VALUES (1, 'first')", &[])
        .unwrap();
    assert_eq!(rows(&mut first, "SELECT v FROM t"), vec![vec!["first"]]);

    // 另一个会话看不到。
    assert_eq!(code(&mut second, "SELECT * FROM t"), "42P01");
    assert_eq!(code(&mut second, "INSERT INTO t VALUES (2, 'x')"), "42P01");

    // 同名 TEMP 表互不冲突。
    second
        .execute("CREATE TEMP TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    second
        .execute("INSERT INTO t VALUES (2, 'second')", &[])
        .unwrap();
    assert_eq!(rows(&mut second, "SELECT v FROM t"), vec![vec!["second"]]);
    assert_eq!(rows(&mut first, "SELECT v FROM t"), vec![vec!["first"]]);

    // 每个会话有自己的 `pg_temp_<pid>`；`current_schema()` 指向自己的。
    let own = rows(&mut first, "SELECT current_schema()")[0][0].clone();
    assert!(own.starts_with("pg_temp_"), "{own}");
    let second_own = rows(&mut second, "SELECT current_schema()")[0][0].clone();
    assert_ne!(own, second_own);
    // `pg_namespace` 像 PG 一样会列出其他会话的临时 schema（元数据可见、数据不可访问）。
    let schemas = rows(
        &mut first,
        "SELECT nspname FROM pg_namespace WHERE nspname LIKE 'pg_temp_%' ORDER BY 1",
    );
    assert_eq!(schemas.len(), 2);

    // 显式限定到别人的临时 schema：按「不存在」处理。
    assert_eq!(
        code(&mut first, &format!("SELECT * FROM {second_own}.t")),
        "42P01"
    );
}

#[test]
fn ordinary_tables_are_not_created_in_temp_schema() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TEMP TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    // 非 TEMP 的建表仍落在 public/main，而不是临时 schema。
    session
        .execute("CREATE TABLE persistent (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    assert_eq!(
        rows(
            &mut session,
            "SELECT schemaname FROM pg_tables WHERE tablename = 'persistent'"
        ),
        vec![vec!["public"]]
    );
    // DROP 未限定名时优先命中临时表。
    session.execute("DROP TABLE t", &[]).unwrap();
    assert_eq!(code(&mut session, "SELECT * FROM t"), "42P01");
    // 持久表还在。
    assert_eq!(
        rows(&mut session, "SELECT count(*) FROM persistent"),
        vec![vec!["0"]]
    );
}

#[test]
fn temp_table_ddl_is_transactional() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("CREATE TEMP TABLE rolled (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute("INSERT INTO rolled VALUES (1)", &[])
        .unwrap();
    session.execute("ROLLBACK", &[]).unwrap();
    assert_eq!(code(&mut session, "SELECT * FROM rolled"), "42P01");
}

#[test]
fn temp_schema_is_dropped_with_the_session() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TEMP TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    let schemas = rows(
        &mut session,
        "SELECT nspname FROM pg_namespace WHERE nspname LIKE 'pg_temp_%'",
    );
    assert_eq!(schemas.len(), 1);

    let mut observer = database.connect();
    drop(session);

    // 临时 schema 与表都已清理，只剩 observer 自己的（如果它建过）。
    assert_eq!(
        rows(
            &mut observer,
            "SELECT count(*) FROM pg_namespace WHERE nspname LIKE 'pg_temp_%'"
        ),
        vec![vec!["0"]]
    );
    assert_eq!(
        rows(
            &mut observer,
            "SELECT count(*) FROM pg_tables WHERE schemaname LIKE 'pg_temp_%'"
        ),
        vec![vec!["0"]]
    );
}
