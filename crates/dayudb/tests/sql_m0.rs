use std::sync::Arc;

use dayudb::{QueryResult, Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn exec(session: &mut Session, sql: &str) -> QueryResult {
    session
        .execute(sql, &[])
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

fn setup_users(session: &mut Session) {
    exec(
        session,
        "CREATE TABLE users (id BIGINT PRIMARY KEY, name TEXT NOT NULL UNIQUE, age BIGINT)",
    );
    exec(
        session,
        "INSERT INTO users (id, name, age) VALUES (1, 'alice', 30), (2, 'bob', 20), (10, 'carol', NULL)",
    );
}

#[test]
fn create_insert_select() {
    let mut session = session();
    setup_users(&mut session);

    let result = exec(&mut session, "SELECT id, name FROM users ORDER BY id");
    assert_eq!(result.columns.len(), 2);
    assert_eq!(result.columns[0].name, "id");
    assert_eq!(result.columns[1].ty.name(), "TEXT");
    let ids: Vec<i64> = result
        .rows
        .iter()
        .map(|row| match row[0] {
            Value::BigInt(value) => value,
            _ => panic!("unexpected value"),
        })
        .collect();
    assert_eq!(ids, vec![1, 2, 10]);
}

#[test]
fn where_order_limit_offset() {
    let mut session = session();
    setup_users(&mut session);

    let result = exec(
        &mut session,
        "SELECT id FROM users WHERE id >= 2 ORDER BY id DESC LIMIT 1 OFFSET 1",
    );
    assert_eq!(result.rows, vec![vec![Value::BigInt(2)]]);
}

#[test]
fn null_semantics_and_sorting() {
    let mut session = session();
    setup_users(&mut session);

    let result = exec(&mut session, "SELECT id FROM users WHERE age = NULL");
    assert!(result.rows.is_empty());

    let result = exec(&mut session, "SELECT id FROM users WHERE age IS NULL");
    assert_eq!(result.rows, vec![vec![Value::BigInt(10)]]);

    let result = exec(&mut session, "SELECT name FROM users ORDER BY age");
    let names: Vec<String> = result
        .rows
        .iter()
        .map(|row| match &row[0] {
            Value::Text(value) => value.clone(),
            _ => panic!("unexpected value"),
        })
        .collect();
    // PostgreSQL 默认：ASC → NULLS LAST。
    assert_eq!(names, vec!["bob", "alice", "carol"]);

    let ordered = |session: &mut Session, sql: &str| -> Vec<String> {
        exec(session, sql)
            .rows
            .iter()
            .map(|row| match &row[0] {
                Value::Text(value) => value.clone(),
                other => other.format(),
            })
            .collect()
    };
    assert_eq!(
        ordered(
            &mut session,
            "SELECT name FROM users ORDER BY age NULLS FIRST"
        ),
        vec!["carol", "bob", "alice"]
    );
    // DESC 默认 NULLS FIRST。
    assert_eq!(
        ordered(&mut session, "SELECT name FROM users ORDER BY age DESC"),
        vec!["carol", "alice", "bob"]
    );
    assert_eq!(
        ordered(
            &mut session,
            "SELECT name FROM users ORDER BY age DESC NULLS LAST"
        ),
        vec!["alice", "bob", "carol"]
    );
}

#[test]
fn update_and_delete() {
    let mut session = session();
    setup_users(&mut session);

    let result = exec(&mut session, "UPDATE users SET age = 21 WHERE id = 2");
    assert_eq!(result.affected, 1);
    let result = exec(&mut session, "SELECT age FROM users WHERE id = 2");
    assert_eq!(result.rows, vec![vec![Value::BigInt(21)]]);

    let result = exec(&mut session, "UPDATE users SET id = 3 WHERE id = 2");
    assert_eq!(result.affected, 1);
    let result = exec(&mut session, "SELECT id FROM users WHERE id = 3");
    assert_eq!(result.rows.len(), 1);
    let result = exec(&mut session, "SELECT id FROM users WHERE id = 2");
    assert!(result.rows.is_empty());

    let result = exec(&mut session, "DELETE FROM users WHERE id = 3");
    assert_eq!(result.affected, 1);
    let result = exec(&mut session, "SELECT id FROM users");
    assert_eq!(result.rows.len(), 2);
}

#[test]
fn explicit_transaction_commit_and_rollback() {
    let mut session = session();
    exec(&mut session, "CREATE TABLE t (id BIGINT PRIMARY KEY)");

    exec(&mut session, "BEGIN");
    exec(&mut session, "INSERT INTO t VALUES (1)");
    exec(&mut session, "ROLLBACK");
    assert!(exec(&mut session, "SELECT * FROM t").rows.is_empty());

    exec(&mut session, "BEGIN");
    exec(&mut session, "INSERT INTO t VALUES (2)");
    exec(&mut session, "COMMIT");
    assert_eq!(exec(&mut session, "SELECT * FROM t").rows.len(), 1);
}

#[test]
fn aborted_transaction_rejects_statements() {
    let mut session = session();
    exec(
        &mut session,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT NOT NULL)",
    );
    exec(&mut session, "BEGIN");
    let error = session
        .execute("INSERT INTO t VALUES (1, NULL)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23502");

    let error = session.execute("SELECT * FROM t", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "25P02");

    exec(&mut session, "ROLLBACK");
    exec(&mut session, "INSERT INTO t VALUES (1, 'ok')");
}

#[test]
fn constraint_and_error_codes() {
    let mut session = session();
    setup_users(&mut session);

    let error = session
        .execute("INSERT INTO users (id, name) VALUES (1, 'dup')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");

    let error = session
        .execute("INSERT INTO users (id, name) VALUES (3, NULL)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23502");

    let error = session
        .execute("INSERT INTO users (id, name) VALUES (3, 'alice')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505", "name is unique");

    let error = session
        .execute("INSERT INTO users (id, name) VALUES ('abc', 'x')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22P02");

    let error = session.execute("SELECT * FROM missing", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42P01");
    assert!(error.to_string().contains("missing"));

    let error = session.execute("SELECT nope FROM users", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42703");

    let error = session.execute("SELECT FROM", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
    assert!(error.position().is_some());
}

#[test]
fn relational_features_are_available() {
    let mut session = session();
    setup_users(&mut session);

    let result = exec(&mut session, "SELECT count(*) FROM users");
    assert_eq!(result.rows, vec![vec![Value::BigInt(3)]]);

    let result = exec(&mut session, "SELECT max(age) FROM users");
    assert_eq!(result.rows, vec![vec![Value::BigInt(30)]]);

    let result = exec(&mut session, "SELECT (SELECT 1)");
    assert_eq!(result.rows, vec![vec![Value::BigInt(1)]]);
}

#[test]
fn quoted_identifiers_keep_case() {
    let mut session = session();
    exec(
        &mut session,
        "CREATE TABLE \"Users\" (id BIGINT PRIMARY KEY)",
    );
    exec(&mut session, "INSERT INTO \"Users\" VALUES (1)");

    let error = session.execute("SELECT * FROM users", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42P01");

    assert_eq!(exec(&mut session, "SELECT * FROM \"Users\"").rows.len(), 1);
}

#[test]
fn parameters_are_typed() {
    let mut session = session();
    setup_users(&mut session);

    let result = session
        .execute("SELECT name FROM users WHERE id = $1", &[Value::BigInt(2)])
        .unwrap();
    assert_eq!(result.rows, vec![vec![Value::Text("bob".into())]]);

    let error = session
        .execute("SELECT name FROM users WHERE id = $1", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42P02");
}

#[test]
fn drop_table_removes_rows() {
    let mut session = session();
    setup_users(&mut session);
    exec(&mut session, "DROP TABLE users");
    let error = session.execute("SELECT * FROM users", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42P01");
}

#[test]
fn multirow_insert_is_atomic() {
    let mut session = session();
    exec(
        &mut session,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT NOT NULL)",
    );
    let error = session
        .execute("INSERT INTO t VALUES (1, 'ok'), (2, NULL)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23502");
    assert!(exec(&mut session, "SELECT * FROM t").rows.is_empty());
}

#[test]
fn select_without_from() {
    let mut session = session();
    let result = exec(&mut session, "SELECT 1, 'x', NULL");
    assert_eq!(result.columns.len(), 3);
    assert_eq!(
        result.rows,
        vec![vec![Value::BigInt(1), Value::Text("x".into()), Value::Null]]
    );
}
