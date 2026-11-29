//! KV 级物理快照、校验、恢复与 PITR 重放。

use dayudb::{AuditMode, Database, Durability, Options, Value};

fn open(path: &std::path::Path) -> Database {
    Database::open_with(
        path,
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap()
}

fn count(database: &Database) -> i64 {
    match &database
        .connect()
        .query("SELECT count(*) FROM t", &[])
        .unwrap()
        .rows[0][0]
    {
        Value::BigInt(value) => *value,
        other => panic!("unexpected count: {other:?}"),
    }
}

fn setup(path: &std::path::Path, rows: i64) -> Database {
    let database = open(path);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    for id in 0..rows {
        session
            .execute(
                "INSERT INTO t VALUES ($1, $2)",
                &[Value::BigInt(id), Value::Text(format!("row-{id}"))],
            )
            .unwrap();
    }
    database
}

#[test]
fn backup_verify_and_restore_roundtrip() {
    let source_dir = tempfile::tempdir().unwrap();
    let database = setup(source_dir.path(), 50);
    let file = source_dir.path().join("snap.bin");

    let info = dayudb::physical_backup(&database, &file).unwrap();
    assert!(info.entries > 0);
    assert_eq!(info.base_csn, dayudb::current_csn(&database).unwrap());

    let verified = dayudb::verify_backup(&file).unwrap();
    assert_eq!(verified.entries, info.entries);
    assert_eq!(verified.base_csn, info.base_csn);

    let target_dir = tempfile::tempdir().unwrap();
    let target = target_dir.path().join("restored");
    let restored = dayudb::physical_restore(&target, &file).unwrap();
    assert_eq!(restored.entries, info.entries);

    let restored_db = open(&target);
    assert_eq!(count(&restored_db), 50);
    let first = restored_db
        .connect()
        .query("SELECT name FROM t WHERE id = 7", &[])
        .unwrap();
    assert_eq!(first.rows[0][0], Value::Text("row-7".into()));
    assert_eq!(dayudb::current_csn(&restored_db).unwrap(), info.base_csn);
}

#[test]
fn online_sql_backup() {
    let dir = tempfile::tempdir().unwrap();
    let database = setup(dir.path(), 10);
    let file = dir.path().join("online.bin");
    let mut session = database.connect();
    let result = session
        .execute(&format!("BACKUP SNAPSHOT TO '{}'", file.display()), &[])
        .unwrap();
    assert!(result.affected > 0);
    assert!(dayudb::verify_backup(&file).unwrap().entries > 0);
}

#[test]
fn non_superuser_cannot_backup() {
    let dir = tempfile::tempdir().unwrap();
    let database = open(dir.path());
    let mut admin = database.connect();
    admin.execute("CREATE ROLE alice LOGIN", &[]).unwrap();
    let mut alice = database.connect_as("alice");
    let error = alice
        .execute(
            &format!(
                "BACKUP SNAPSHOT TO '{}'",
                dir.path().join("x.bin").display()
            ),
            &[],
        )
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42501");
}

#[test]
fn pitr_export_and_replay() {
    let source_dir = tempfile::tempdir().unwrap();
    let database = setup(source_dir.path(), 1);
    let base_csn = dayudb::current_csn(&database).unwrap();
    let snapshot = source_dir.path().join("base.bin");
    dayudb::physical_backup(&database, &snapshot).unwrap();

    let mut session = database.connect();
    session
        .execute("INSERT INTO t VALUES (100, 'a')", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (101, 'b')", &[])
        .unwrap();
    assert!(dayudb::current_csn(&database).unwrap() > base_csn);

    let changes = source_dir.path().join("changes.bin");
    let exported = dayudb::export_changes(&database, &changes, base_csn, 0).unwrap();
    assert!(exported.entries >= 2);

    let target_dir = tempfile::tempdir().unwrap();
    let target = target_dir.path().join("restored");
    dayudb::physical_restore(&target, &snapshot).unwrap();
    let restored = open(&target);
    assert_eq!(count(&restored), 1);

    let applied = dayudb::replay_changes(&restored, &changes, 0).unwrap();
    assert_eq!(applied, exported.entries);
    assert_eq!(count(&restored), 3);
    assert!(dayudb::current_csn(&restored).unwrap() >= dayudb::current_csn(&database).unwrap());
}

#[test]
fn pitr_to_csn_stops_early() {
    let source_dir = tempfile::tempdir().unwrap();
    let database = setup(source_dir.path(), 1);
    let base_csn = dayudb::current_csn(&database).unwrap();
    let snapshot = source_dir.path().join("base.bin");
    dayudb::physical_backup(&database, &snapshot).unwrap();

    let mut session = database.connect();
    session
        .execute("INSERT INTO t VALUES (100, 'a')", &[])
        .unwrap();
    let first_csn = dayudb::current_csn(&database).unwrap();
    session
        .execute("INSERT INTO t VALUES (101, 'b')", &[])
        .unwrap();
    assert!(dayudb::current_csn(&database).unwrap() > first_csn);

    let changes = source_dir.path().join("changes.bin");
    dayudb::export_changes(&database, &changes, base_csn, 0).unwrap();

    let target_dir = tempfile::tempdir().unwrap();
    let target = target_dir.path().join("restored");
    dayudb::physical_restore(&target, &snapshot).unwrap();
    let restored = open(&target);
    dayudb::replay_changes(&restored, &changes, first_csn).unwrap();
    assert_eq!(count(&restored), 2);
}

#[test]
fn corrupted_backup_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let database = setup(dir.path(), 5);
    let file = dir.path().join("snap.bin");
    dayudb::physical_backup(&database, &file).unwrap();

    let mut bytes = std::fs::read(&file).unwrap();
    let index = bytes.len() / 2;
    bytes[index] ^= 0xFF;
    std::fs::write(&file, &bytes).unwrap();
    assert!(dayudb::verify_backup(&file).is_err());

    let target_dir = tempfile::tempdir().unwrap();
    let target = target_dir.path().join("restored");
    assert!(dayudb::physical_restore(&target, &file).is_err());
    assert!(!target.exists());
}

#[test]
fn restore_requires_empty_target() {
    let dir = tempfile::tempdir().unwrap();
    let database = setup(dir.path(), 2);
    let file = dir.path().join("snap.bin");
    dayudb::physical_backup(&database, &file).unwrap();

    let target_dir = tempfile::tempdir().unwrap();
    let target = target_dir.path().join("restored");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("keep"), b"x").unwrap();
    assert!(dayudb::physical_restore(&target, &file).is_err());
}
