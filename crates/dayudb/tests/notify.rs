//! `LISTEN` / `UNLISTEN` / `NOTIFY` 的事务语义：
//! 全部在**提交时**生效，回滚（含回滚到 savepoint）丢弃。
//!
//! 投递由协议层/宿主负责（`Session::take_notifications`）。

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

fn notifications(session: &mut Session) -> Vec<(String, String)> {
    session.take_notifications()
}

#[test]
fn notify_is_delivered_at_commit_only() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("NOTIFY chan, 'hello'", &[]).unwrap();
    // 未提交：不可见。
    assert!(notifications(&mut session).is_empty());
    session.execute("COMMIT", &[]).unwrap();
    assert_eq!(
        notifications(&mut session),
        vec![("chan".to_string(), "hello".to_string())]
    );
    // 取走之后不再重复投递。
    assert!(notifications(&mut session).is_empty());
}

#[test]
fn rollback_discards_notify() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("NOTIFY chan, 'dropped'", &[]).unwrap();
    session.execute("ROLLBACK", &[]).unwrap();
    assert!(notifications(&mut session).is_empty());

    // 失败事务（aborted）里的 NOTIFY 同样丢弃。
    session.execute("BEGIN", &[]).unwrap();
    session.execute("NOTIFY chan, 'aborted'", &[]).unwrap();
    assert!(session
        .execute("INSERT INTO missing VALUES (1)", &[])
        .is_err());
    assert!(session.execute("COMMIT", &[]).is_err());
    assert!(notifications(&mut session).is_empty());
}

#[test]
fn notify_deduplicates_within_transaction() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("NOTIFY chan, 'same'", &[]).unwrap();
    session.execute("NOTIFY chan, 'same'", &[]).unwrap();
    session.execute("NOTIFY chan, 'other'", &[]).unwrap();
    session.execute("COMMIT", &[]).unwrap();
    assert_eq!(
        notifications(&mut session),
        vec![
            ("chan".to_string(), "same".to_string()),
            ("chan".to_string(), "other".to_string()),
        ]
    );
}

#[test]
fn autocommit_notify_delivers_immediately() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("NOTIFY chan, 'one shot'", &[]).unwrap();
    assert_eq!(
        notifications(&mut session),
        vec![("chan".to_string(), "one shot".to_string())]
    );
}

#[test]
fn savepoint_rollback_discards_notify() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("NOTIFY chan, 'kept'", &[]).unwrap();
    session.execute("SAVEPOINT s1", &[]).unwrap();
    session.execute("NOTIFY chan, 'dropped'", &[]).unwrap();
    session.execute("ROLLBACK TO SAVEPOINT s1", &[]).unwrap();
    session.execute("COMMIT", &[]).unwrap();
    assert_eq!(
        notifications(&mut session),
        vec![("chan".to_string(), "kept".to_string())]
    );
}

#[test]
fn listen_is_transactional() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("LISTEN alpha", &[]).unwrap();
    assert!(session.listened_channels().is_empty());
    session.execute("COMMIT", &[]).unwrap();
    assert_eq!(session.listened_channels(), vec!["alpha".to_string()]);

    // 回滚撤销订阅。
    session.execute("BEGIN", &[]).unwrap();
    session.execute("LISTEN beta", &[]).unwrap();
    session.execute("ROLLBACK", &[]).unwrap();
    assert_eq!(session.listened_channels(), vec!["alpha".to_string()]);

    // UNLISTEN / UNLISTEN * 同样在提交时生效。
    session.execute("BEGIN", &[]).unwrap();
    session.execute("UNLISTEN alpha", &[]).unwrap();
    assert_eq!(session.listened_channels(), vec!["alpha".to_string()]);
    session.execute("COMMIT", &[]).unwrap();
    assert!(session.listened_channels().is_empty());

    session.execute("LISTEN alpha", &[]).unwrap();
    session.execute("LISTEN beta", &[]).unwrap();
    session.execute("UNLISTEN *", &[]).unwrap();
    assert!(session.listened_channels().is_empty());
}

#[test]
fn notify_channel_is_lowercased_and_payload_optional() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("NOTIFY MixedCase", &[]).unwrap();
    assert_eq!(
        notifications(&mut session),
        vec![("mixedcase".to_string(), String::new())]
    );
}
