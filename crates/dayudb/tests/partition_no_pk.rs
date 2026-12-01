//! 无主键分区表：隐藏 rowid 子表、父表 DML、COPY 与 DDL 限制。

use dayudb::{AuditMode, Database, Durability, Options, QueryResult};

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

fn exec(database: &Database, sql: &str) -> QueryResult {
    database
        .connect()
        .execute(sql, &[])
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

fn rows(database: &Database, sql: &str) -> Vec<Vec<String>> {
    exec(database, sql)
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn state(database: &Database, sql: &str) -> String {
    match database.connect().execute(sql, &[]) {
        Ok(result) => panic!("{sql} unexpectedly succeeded: {:?}", result.rows),
        Err(error) => error.sqlstate().to_string(),
    }
}

fn setup(database: &Database) {
    exec(
        database,
        "CREATE TABLE events (v BIGINT, note TEXT) PARTITION BY RANGE (v)",
    );
    exec(
        database,
        "CREATE TABLE events_low PARTITION OF events FOR VALUES FROM (0) TO (100)",
    );
    exec(
        database,
        "CREATE TABLE events_high PARTITION OF events FOR VALUES FROM (100) TO (200)",
    );
    exec(
        database,
        "INSERT INTO events VALUES (10, 'a'), (150, 'b'), (99, 'c')",
    );
}

#[test]
fn no_pk_partitions_route_and_read_through_parent() {
    let (_dir, database) = open();
    setup(&database);
    assert_eq!(
        rows(&database, "SELECT v, note FROM events ORDER BY v"),
        vec![
            vec!["10".to_string(), "a".to_string()],
            vec!["99".to_string(), "c".to_string()],
            vec!["150".to_string(), "b".to_string()],
        ]
    );
    assert_eq!(
        rows(&database, "SELECT v FROM events_low ORDER BY v"),
        vec![vec!["10".to_string()], vec!["99".to_string()]]
    );
    assert_eq!(
        rows(&database, "SELECT v FROM events_high"),
        vec![vec!["150".to_string()]]
    );

    // 直接写子表也分配该子表的 rowid。
    exec(&database, "INSERT INTO events_low VALUES (5, 'direct')");
    assert_eq!(
        rows(&database, "SELECT note FROM events_low WHERE v = 5"),
        vec![vec!["direct".to_string()]]
    );
    assert_eq!(
        state(&database, "INSERT INTO events VALUES (200, 'outside')"),
        "23514"
    );

    let star = exec(&database, "SELECT * FROM events");
    assert_eq!(star.columns.len(), 2);
    assert!(star.columns.iter().all(|column| column.name != "rowid"));
}

#[test]
fn parent_update_and_delete_visit_each_partition() {
    let (_dir, database) = open();
    setup(&database);
    let updated = exec(&database, "UPDATE events SET note = 'low' WHERE v = 10");
    assert_eq!(updated.affected, 1);
    let updated = exec(&database, "UPDATE events SET note = 'high' WHERE v >= 100");
    assert_eq!(updated.affected, 1);
    assert_eq!(
        rows(&database, "SELECT v, note FROM events ORDER BY v"),
        vec![
            vec!["10".to_string(), "low".to_string()],
            vec!["99".to_string(), "c".to_string()],
            vec!["150".to_string(), "high".to_string()],
        ]
    );

    let deleted = exec(&database, "DELETE FROM events WHERE v = 150");
    assert_eq!(deleted.affected, 1);
    assert_eq!(
        rows(&database, "SELECT count(*) FROM events"),
        vec![vec!["2".to_string()]]
    );
    assert_eq!(
        rows(&database, "SELECT count(*) FROM events_high"),
        vec![vec!["0".to_string()]]
    );

    let returned = exec(
        &database,
        "INSERT INTO events VALUES (120, 'new') RETURNING *",
    );
    assert_eq!(returned.columns.len(), 2);
    assert_eq!(returned.rows[0][0].format(), "120");
}

#[test]
fn truncate_parent_resets_child_rowids() {
    let (_dir, database) = open();
    setup(&database);
    exec(&database, "TRUNCATE events");
    assert_eq!(
        rows(&database, "SELECT count(*) FROM events"),
        vec![vec!["0".to_string()]]
    );
    exec(&database, "INSERT INTO events VALUES (10, 'again')");
    exec(&database, "INSERT INTO events VALUES (150, 'again')");
    assert_eq!(
        rows(&database, "SELECT v FROM events ORDER BY v"),
        vec![vec!["10".to_string()], vec!["150".to_string()]]
    );
}

#[test]
fn copy_to_and_from_parent_covers_partitions() {
    let (dir, database) = open();
    setup(&database);
    let path = dir.path().join("events.tsv");
    let copied = exec(&database, &format!("COPY events TO '{}'", path.display()));
    assert_eq!(copied.affected, 3);
    exec(&database, "TRUNCATE events");
    exec(&database, &format!("COPY events FROM '{}'", path.display()));
    assert_eq!(
        rows(&database, "SELECT count(*) FROM events"),
        vec![vec!["3".to_string()]]
    );
    assert_eq!(
        rows(&database, "SELECT count(*) FROM events_high"),
        vec![vec!["1".to_string()]]
    );
}

#[test]
fn for_update_on_parent_locks_child_rows() {
    let (_dir, database) = open();
    setup(&database);
    let mut writer = database.connect();
    writer.execute("BEGIN", &[]).unwrap();
    writer
        .execute("SELECT * FROM events FOR UPDATE", &[])
        .unwrap();

    let mut other = database.connect();
    let error = other
        .execute("SELECT * FROM events FOR UPDATE NOWAIT", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "55P03");
    writer.execute("ROLLBACK", &[]).unwrap();
    other
        .execute("SELECT * FROM events FOR UPDATE NOWAIT", &[])
        .unwrap();
}

#[test]
fn unsupported_partition_ddl_is_rejected() {
    let (_dir, database) = open();
    setup(&database);
    assert_eq!(
        state(&database, "CREATE INDEX events_v ON events (v)"),
        "0A000"
    );
    // 子表索引正常；唯一性按子表生效。
    exec(
        &database,
        "CREATE UNIQUE INDEX events_low_v ON events_low (v)",
    );
    assert_eq!(
        state(&database, "INSERT INTO events_low VALUES (10, 'dup')"),
        "23505"
    );
    assert_eq!(
        state(
            &database,
            "MERGE INTO events e USING events_low l ON e.v = l.v WHEN MATCHED THEN UPDATE SET note = 'x'",
        ),
        "0A000"
    );
    assert_eq!(
        state(
            &database,
            "INSERT INTO events VALUES (10, 'x') ON CONFLICT DO NOTHING",
        ),
        "0A000"
    );
}

#[test]
fn logical_dump_restore_no_pk_partitions() {
    let (_dir, source) = open();
    setup(&source);
    let sql = dayudb::dump(&source).unwrap();
    assert!(sql.contains("PARTITION BY RANGE"), "{sql}");

    let (_dir2, target) = open();
    dayudb::restore(&target, &sql).unwrap();
    assert_eq!(
        rows(&target, "SELECT v FROM events ORDER BY v"),
        vec![
            vec!["10".to_string()],
            vec!["99".to_string()],
            vec!["150".to_string()],
        ]
    );
    // 恢复后子表 rowid 从 0 重分配，路由与后续写入仍正常。
    exec(&target, "INSERT INTO events VALUES (11, 'after')");
    assert_eq!(
        rows(&target, "SELECT count(*) FROM events_low"),
        vec![vec!["3".to_string()]]
    );
}

#[test]
fn partitions_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let database = Database::open_with(
            dir.path(),
            Options {
                durability: Durability::Buffered,
                max_txn_age: None,
                audit: AuditMode::Off,
            },
        )
        .unwrap();
        setup(&database);
    }
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    exec(&database, "INSERT INTO events VALUES (12, 'reopen')");
    assert_eq!(
        rows(&database, "SELECT v FROM events ORDER BY v"),
        vec![
            vec!["10".to_string()],
            vec!["12".to_string()],
            vec!["99".to_string()],
            vec!["150".to_string()],
        ]
    );
}
