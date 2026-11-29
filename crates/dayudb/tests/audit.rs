//! R6 审计：采集规则、失败记录、哈希链、清理与 CDC 排除。

use std::time::Duration;

use dayudb::{AuditMode, Database, Durability, Options};

fn open(mode: AuditMode) -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: mode,
        },
    )
    .unwrap();
    (dir, database)
}

#[test]
fn ddl_mode_records_ddl_and_admin_but_not_dml() {
    let (_dir, database) = open(AuditMode::Ddl);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.execute("CREATE ROLE alice LOGIN", &[]).unwrap();

    let events = database.audit_events(None, 100).unwrap();
    assert!(events
        .iter()
        .any(|event| event.statement.contains("CREATE TABLE") && event.action == "DDL"));
    assert!(events
        .iter()
        .any(|event| { event.statement.contains("CREATE ROLE") && event.action == "ADMIN" }));
    assert!(!events
        .iter()
        .any(|event| event.statement.starts_with("INSERT")));
}

#[test]
fn failure_is_recorded_with_sqlstate() {
    let (_dir, database) = open(AuditMode::Ddl);
    let mut admin = database.connect();
    admin.execute("CREATE ROLE alice LOGIN", &[]).unwrap();
    admin
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    admin.execute("GRANT SELECT ON t TO alice", &[]).unwrap();

    let mut alice = database.connect_as("alice");
    let error = alice.execute("INSERT INTO t VALUES (1)", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42501");

    let events = database.audit_events(None, 100).unwrap();
    let event = events
        .iter()
        .find(|event| event.sqlstate.as_deref() == Some("42501"))
        .expect("permission failure should be audited");
    assert_eq!(event.user, "alice");
    assert!(event.statement.starts_with("INSERT"));
    assert_eq!(event.pid, alice.pid());
}

#[test]
fn failed_statement_inside_transaction_is_recorded() {
    let (_dir, database) = open(AuditMode::Ddl);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    let error = session
        .execute("INSERT INTO t VALUES (1)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
    session.execute("ROLLBACK", &[]).unwrap();

    let events = database.audit_events(None, 100).unwrap();
    assert!(events
        .iter()
        .any(|event| event.sqlstate.as_deref() == Some("23505")));
}

#[test]
fn all_mode_records_dml_and_queries() {
    let (_dir, database) = open(AuditMode::All);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1), (2)", &[])
        .unwrap();
    session.query("SELECT count(*) FROM t", &[]).unwrap();

    let events = database.audit_events(None, 100).unwrap();
    assert!(events
        .iter()
        .any(|event| event.action == "DML" && event.affected == 2));
    assert!(events
        .iter()
        .any(|event| event.action == "QUERY" && event.statement.starts_with("SELECT")));
}

#[test]
fn hash_chain_verifies_and_survives_prune() {
    let (dir, database) = open(AuditMode::Ddl);
    let mut session = database.connect();
    for index in 0..3 {
        session
            .execute(
                &format!("CREATE TABLE t{index} (id BIGINT PRIMARY KEY)"),
                &[],
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(3));
    }
    let verification = database.verify_audit().unwrap();
    assert!(verification.valid, "{:?}", verification.problem);
    assert!(verification.events >= 3);

    let events = database.audit_events(None, 100).unwrap();
    let cutoff = events.last().unwrap().ts_micros;
    let removed = database.prune_audit(cutoff).unwrap();
    assert!(removed >= 1, "expected to prune earlier events");
    let verification = database.verify_audit().unwrap();
    assert!(verification.valid, "{:?}", verification.problem);

    // 清理后重新打开仍能校验（锚点已持久化）。
    drop(session);
    drop(database);
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    assert!(database.verify_audit().unwrap().valid);
}

#[test]
fn audit_is_not_part_of_cdc() {
    let (_dir, database) = open(AuditMode::Ddl);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    let changes = dayudb::changes(&database, 0, 10_000).unwrap();
    assert!(!changes.is_empty());
    assert!(changes
        .iter()
        .all(|entry| !entry.key.starts_with(b"/ns/main/db/main/!audit/")));
}

#[test]
fn off_mode_records_nothing() {
    let (_dir, database) = open(AuditMode::Off);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    assert!(database.audit_events(None, 100).unwrap().is_empty());
    assert_eq!(database.verify_audit().unwrap().events, 0);
}
