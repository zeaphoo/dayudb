//! R6 运维：`max_txn_age` 长事务保护、变更日志清理。

use std::time::Duration;

use dayudb::{Database, Durability, Options, Value};

fn open(max_age: Option<Duration>) -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Buffered,
            max_txn_age: max_age,
            audit: dayudb::AuditMode::Off,
        },
    )
    .unwrap();
    (dir, database)
}

#[test]
fn long_transaction_is_rolled_back() {
    let (_dir, database) = open(Some(Duration::from_millis(40)));
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    assert_eq!(database.active_transactions().0, 1);

    std::thread::sleep(Duration::from_millis(80));

    let error = session.execute("SELECT 1", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "25P03");
    assert_eq!(session.transaction_status(), b'I');
    assert_eq!(database.active_transactions().0, 0);

    // 回滚生效，会话可以继续使用。
    session.execute("INSERT INTO t VALUES (2)", &[]).unwrap();
    let result = session.query("SELECT count(*) FROM t", &[]).unwrap();
    assert_eq!(result.rows[0][0], Value::BigInt(1));
}

#[test]
fn short_transaction_is_not_aborted() {
    let (_dir, database) = open(Some(Duration::from_secs(30)));
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.execute("COMMIT", &[]).unwrap();
    assert_eq!(session.transaction_status(), b'I');
    let result = session.query("SELECT count(*) FROM t", &[]).unwrap();
    assert_eq!(result.rows[0][0], Value::BigInt(1));
}

#[test]
fn max_txn_age_disabled_by_default() {
    let (_dir, database) = open(None);
    let mut session = database.connect();
    session.execute("BEGIN", &[]).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    session.execute("SELECT 1", &[]).unwrap();
    session.execute("ROLLBACK", &[]).unwrap();
}

#[test]
fn prune_changes_removes_old_entries_and_keeps_watermark() {
    let (_dir, database) = open(None);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (2)", &[]).unwrap();
    let watermark = dayudb::current_csn(&database).unwrap();
    assert!(watermark >= 2);

    let removed = dayudb::prune_changes(&database, watermark).unwrap();
    assert!(removed >= 1);
    let remaining = dayudb::changes(&database, 0, 100).unwrap();
    assert!(remaining.iter().all(|entry| entry.csn >= watermark));
    // CSN 水位被保留：清理后 current_csn 不回退。
    assert_eq!(dayudb::current_csn(&database).unwrap(), watermark);

    // 清理后仍可写入，且新 CSN 更大。
    session.execute("INSERT INTO t VALUES (3)", &[]).unwrap();
    assert!(dayudb::current_csn(&database).unwrap() > watermark);
}

#[test]
fn prune_changes_zero_is_noop() {
    let (_dir, database) = open(None);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    let before = dayudb::changes(&database, 0, 100).unwrap().len();
    assert_eq!(dayudb::prune_changes(&database, 0).unwrap(), 0);
    assert_eq!(dayudb::changes(&database, 0, 100).unwrap().len(), before);
}
