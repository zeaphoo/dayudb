//! 行锁：`FOR UPDATE [NOWAIT|SKIP LOCKED]`；表锁：`LOCK TABLE`。

use dayudb::{AuditMode, Database, Durability, Options};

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

#[test]
fn skip_locked_skips_rows_held_by_another_transaction() {
    let (_dir, database) = open();
    let mut writer = database.connect();
    writer
        .execute(
            "CREATE TABLE tasks (id BIGINT PRIMARY KEY, state TEXT)",
            &[],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO tasks VALUES (1, 'new'), (2, 'new'), (3, 'new')",
            &[],
        )
        .unwrap();

    writer.execute("BEGIN", &[]).unwrap();
    let locked = writer
        .execute("SELECT id FROM tasks ORDER BY id LIMIT 1 FOR UPDATE", &[])
        .unwrap();
    assert_eq!(locked.rows[0][0].format(), "1");

    let mut worker = database.connect();
    let skipped = worker
        .execute(
            "SELECT id FROM tasks ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED",
            &[],
        )
        .unwrap();
    assert_eq!(skipped.rows.len(), 1);
    assert_eq!(skipped.rows[0][0].format(), "2");

    writer.execute("ROLLBACK", &[]).unwrap();
    let after = worker
        .execute(
            "SELECT id FROM tasks ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED",
            &[],
        )
        .unwrap();
    assert_eq!(after.rows[0][0].format(), "1");
}

#[test]
fn nowait_reports_lock_conflict() {
    let (_dir, database) = open();
    let mut writer = database.connect();
    writer
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    writer.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    writer.execute("BEGIN", &[]).unwrap();
    writer.execute("SELECT id FROM t FOR UPDATE", &[]).unwrap();

    let mut other = database.connect();
    let error = other
        .execute("SELECT id FROM t FOR UPDATE NOWAIT", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "55P03");
    writer.execute("ROLLBACK", &[]).unwrap();
    other
        .execute("SELECT id FROM t FOR UPDATE NOWAIT", &[])
        .unwrap();
}

#[test]
fn lock_table_modes_and_nowait() {
    let (_dir, database) = open();
    let mut first = database.connect();
    first
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();

    let mut second = database.connect();
    let error = second
        .execute("LOCK TABLE t IN ACCESS EXCLUSIVE MODE", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "25P01");

    first.execute("BEGIN", &[]).unwrap();
    first
        .execute("LOCK TABLE t IN ACCESS SHARE MODE", &[])
        .unwrap();
    second.execute("BEGIN", &[]).unwrap();
    second
        .execute("LOCK TABLE t IN ACCESS SHARE MODE", &[])
        .unwrap();
    // PG 的冲突矩阵：ACCESS SHARE 只与 ACCESS EXCLUSIVE 冲突。
    second
        .execute("LOCK TABLE t IN EXCLUSIVE MODE NOWAIT", &[])
        .unwrap();
    let error = second
        .execute("LOCK TABLE t IN ACCESS EXCLUSIVE MODE NOWAIT", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "55P03");
    second.execute("ROLLBACK", &[]).unwrap();

    let mut third = database.connect();
    third.execute("BEGIN", &[]).unwrap();
    let error = third
        .execute("LOCK TABLE t IN ACCESS EXCLUSIVE MODE NOWAIT", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "55P03");
    third.execute("ROLLBACK", &[]).unwrap();

    first.execute("ROLLBACK", &[]).unwrap();
    third.execute("BEGIN", &[]).unwrap();
    third
        .execute("LOCK TABLE t IN ACCESS EXCLUSIVE MODE NOWAIT", &[])
        .unwrap();
    third.execute("COMMIT", &[]).unwrap();
}
