//! `SET` 白名单、作用域、`synchronous_commit` 与 `statement_timeout`。

use std::sync::Arc;

use dayudb::{AuditMode, Database, Durability, LockManager, Options, Session};
use dayudb_storage::{Engine, EngineOptions};
use dayudb_storage_fjall::FjallEngine;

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

fn show(session: &mut Session, name: &str) -> String {
    session.execute(&format!("SHOW {name}"), &[]).unwrap().rows[0][0].format()
}

#[test]
fn unknown_unsupported_and_read_only_parameters_error() {
    let (_dir, database) = open();
    let mut session = database.connect();

    let error = session.execute("SET no_such_param = 1", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42704");
    let error = session.execute("SET work_mem = '4MB'", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
    let error = session
        .execute("SET server_version = '15.0'", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "55P02");
    let error = session
        .execute("SET statement_timeout = 'soon'", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22023");
    let error = session
        .execute("SET synchronous_commit = 'maybe'", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22023");
    session.execute("SET search_path = 'other'", &[]).unwrap();
    assert_eq!(show(&mut session, "search_path"), "other");
}

#[test]
fn show_and_reset_validate_parameters() {
    let (_dir, database) = open();
    let mut session = database.connect();

    assert_eq!(
        session
            .execute("SHOW no_such_param", &[])
            .unwrap_err()
            .sqlstate(),
        "42704"
    );
    assert_eq!(
        session
            .execute("RESET no_such_param", &[])
            .unwrap_err()
            .sqlstate(),
        "42704"
    );

    session
        .execute("SET application_name = 'migrator'", &[])
        .unwrap();
    assert_eq!(show(&mut session, "application_name"), "migrator");
    session.execute("RESET application_name", &[]).unwrap();
    assert_eq!(show(&mut session, "application_name"), "");
}

#[test]
fn show_all_lists_only_whitelisted_parameters() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let result = session.execute("SHOW ALL", &[]).unwrap();
    let names: Vec<String> = result
        .rows
        .iter()
        .map(|row| row[0].format().to_ascii_lowercase())
        .collect();
    assert!(names.contains(&"synchronous_commit".to_string()));
    assert!(names.contains(&"statement_timeout".to_string()));
    assert!(!names.contains(&"work_mem".to_string()));
}

#[test]
fn set_local_only_lasts_for_the_transaction() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("SET application_name = 'app'", &[])
        .unwrap();

    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("SET LOCAL application_name = 'tmp'", &[])
        .unwrap();
    assert_eq!(show(&mut session, "application_name"), "tmp");
    session.execute("COMMIT", &[]).unwrap();
    assert_eq!(show(&mut session, "application_name"), "app");

    let error = session
        .execute("SET LOCAL application_name = 'tmp'", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "25P01");
}

#[test]
fn rollback_restores_settings() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("SET application_name = 'app'", &[])
        .unwrap();

    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("SET application_name = 'tmp'", &[])
        .unwrap();
    assert_eq!(show(&mut session, "application_name"), "tmp");
    session.execute("ROLLBACK", &[]).unwrap();
    assert_eq!(show(&mut session, "application_name"), "app");
}

#[test]
fn reset_all_restores_defaults() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("SET application_name = 'app'", &[])
        .unwrap();
    session
        .execute("SET statement_timeout = '5s'", &[])
        .unwrap();

    session.execute("RESET ALL", &[]).unwrap();
    assert_eq!(show(&mut session, "application_name"), "");
    assert_eq!(show(&mut session, "statement_timeout"), "0");
}

#[test]
fn synchronous_commit_controls_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let fjall = Arc::new(
        FjallEngine::open(
            dir.path(),
            EngineOptions {
                durability: Durability::Sync,
            },
        )
        .unwrap(),
    );
    let engine: Arc<dyn Engine> = fjall.clone();
    let mut session = Session::with_lock_manager(engine, Arc::new(LockManager::new()));
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();

    session
        .execute("SET synchronous_commit = off", &[])
        .unwrap();
    let before = fjall.persist_calls();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    assert_eq!(fjall.persist_calls(), before, "off 不应在提交时触发持久化");

    session.execute("SET synchronous_commit = on", &[]).unwrap();
    let before = fjall.persist_calls();
    session.execute("INSERT INTO t VALUES (2)", &[]).unwrap();
    assert!(fjall.persist_calls() > before, "on 必须在提交时持久化");

    // 缓冲写入最终可被后续同步提交刷新。
    session
        .execute("SET synchronous_commit = off", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (3)", &[]).unwrap();
    session.execute("SET synchronous_commit = on", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (4)", &[]).unwrap();
    assert_eq!(show(&mut session, "synchronous_commit"), "on");
}

#[test]
fn statement_timeout_interrupts_scan() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE big (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    let values = (0..1_200)
        .map(|value| format!("({value})"))
        .collect::<Vec<_>>()
        .join(",");
    session
        .execute(&format!("INSERT INTO big VALUES {values}"), &[])
        .unwrap();

    session.execute("SET statement_timeout = 1", &[]).unwrap();
    let error = session
        .execute("SELECT count(*) FROM big a CROSS JOIN big b", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "57014");

    session.execute("SET statement_timeout = 0", &[]).unwrap();
    session.execute("SELECT count(*) FROM big", &[]).unwrap();
}

#[test]
fn statement_timeout_aborts_explicit_transaction() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE big (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    let values = (0..1_200)
        .map(|value| format!("({value})"))
        .collect::<Vec<_>>()
        .join(",");
    session
        .execute(&format!("INSERT INTO big VALUES {values}"), &[])
        .unwrap();

    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("SET LOCAL statement_timeout = '1ms'", &[])
        .unwrap();
    let error = session
        .execute("SELECT count(*) FROM big a CROSS JOIN big b", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "57014");
    assert_eq!(
        session.execute("SELECT 1", &[]).unwrap_err().sqlstate(),
        "25P02"
    );
    session.execute("ROLLBACK", &[]).unwrap();
    // SET LOCAL 随事务回滚消失。
    assert_eq!(show(&mut session, "statement_timeout"), "0");
}

#[test]
fn duration_values_are_normalized() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("SET statement_timeout = '30s'", &[])
        .unwrap();
    assert_eq!(show(&mut session, "statement_timeout"), "30s");
    session
        .execute("SET statement_timeout = '250ms'", &[])
        .unwrap();
    assert_eq!(show(&mut session, "statement_timeout"), "250ms");
    let error = session
        .execute("SET statement_timeout = -1", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22023");
}

#[test]
fn planner_gucs_are_accepted_and_shown() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(show(&mut session, "enable_seqscan"), "on");
    session.execute("SET enable_seqscan = off", &[]).unwrap();
    assert_eq!(show(&mut session, "enable_seqscan"), "off");
    session
        .execute("SET parallel_setup_cost = 42", &[])
        .unwrap();
    assert_eq!(show(&mut session, "parallel_setup_cost"), "42");
    session.execute("SET enable_nestloop = false", &[]).unwrap();
    assert_eq!(show(&mut session, "enable_nestloop"), "off");
    session.execute("RESET enable_seqscan", &[]).unwrap();
    assert_eq!(show(&mut session, "enable_seqscan"), "on");
    let error = session
        .execute("SET enable_no_such_thing = on", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42704");
}
