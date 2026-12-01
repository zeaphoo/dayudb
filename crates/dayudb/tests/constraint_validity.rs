//! `NOT VALID` 与 `VALIDATE CONSTRAINT`：已有行跳过，新写入仍检查。

use std::sync::Arc;

use dayudb::Session;
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn text(session: &mut Session, sql: &str) -> String {
    session.query(sql, &[]).unwrap().rows[0][0].format()
}

#[test]
fn check_not_valid_and_validate() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, n BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, -1)", &[])
        .unwrap();
    session
        .execute(
            "ALTER TABLE t ADD CONSTRAINT n_positive CHECK (n > 0) NOT VALID",
            &[],
        )
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT convalidated FROM pg_constraint WHERE conname = 'n_positive'"
        ),
        "f"
    );
    // 已有坏行保留，但新写入被拒绝。
    assert_eq!(text(&mut session, "SELECT count(*) FROM t"), "1");
    let error = session
        .execute("INSERT INTO t VALUES (2, -2)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23514");

    let error = session
        .execute("ALTER TABLE t VALIDATE CONSTRAINT n_positive", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23514");
    session.execute("UPDATE t SET n = 1", &[]).unwrap();
    session
        .execute("ALTER TABLE t VALIDATE CONSTRAINT n_positive", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT convalidated FROM pg_constraint WHERE conname = 'n_positive'"
        ),
        "t"
    );
}

#[test]
fn foreign_key_not_valid_and_validate() {
    let mut session = session();
    session
        .execute("CREATE TABLE p (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute("CREATE TABLE c (id BIGINT PRIMARY KEY, pid BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO c VALUES (1, 99)", &[])
        .unwrap();
    session
        .execute(
            "ALTER TABLE c ADD CONSTRAINT c_pid_fkey FOREIGN KEY (pid) REFERENCES p(id) NOT VALID",
            &[],
        )
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT convalidated FROM pg_constraint WHERE conname = 'c_pid_fkey'"
        ),
        "f"
    );
    let error = session
        .execute("INSERT INTO c VALUES (2, 100)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23503");
    let error = session
        .execute("ALTER TABLE c VALIDATE CONSTRAINT c_pid_fkey", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23503");
    session.execute("INSERT INTO p VALUES (99)", &[]).unwrap();
    session
        .execute("ALTER TABLE c VALIDATE CONSTRAINT c_pid_fkey", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT convalidated FROM pg_constraint WHERE conname = 'c_pid_fkey'"
        ),
        "t"
    );
}

#[test]
fn deferrable_constraints_are_explicitly_rejected() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute(
            "ALTER TABLE t ADD CONSTRAINT positive CHECK (id > 0) NOT DEFERRABLE INITIALLY IMMEDIATE",
            &[],
        )
        .unwrap();
    let error = session
        .execute(
            "ALTER TABLE t ADD CONSTRAINT deferred CHECK (id > 0) DEFERRABLE",
            &[],
        )
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
}
