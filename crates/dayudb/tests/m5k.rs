//! M5k：分区表（RANGE / LIST）。

use dayudb::{Database, QueryResult};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    (dir, db)
}

fn exec(db: &Database, sql: &str) -> QueryResult {
    db.connect()
        .execute(sql, &[])
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

fn rows(db: &Database, sql: &str) -> Vec<Vec<String>> {
    exec(db, sql)
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn state(db: &Database, sql: &str) -> String {
    match db.connect().execute(sql, &[]) {
        Ok(result) => panic!("{sql} unexpectedly succeeded: {:?}", result.rows),
        Err(error) => error.sqlstate().to_string(),
    }
}

fn setup_range(db: &Database) {
    exec(
        db,
        "CREATE TABLE events (id BIGINT PRIMARY KEY, bucket BIGINT, note TEXT) PARTITION BY RANGE (bucket)",
    );
    exec(
        db,
        "CREATE TABLE events_low PARTITION OF events FOR VALUES FROM (0) TO (100)",
    );
    exec(
        db,
        "CREATE TABLE events_high PARTITION OF events FOR VALUES FROM (100) TO (200)",
    );
}

#[test]
fn range_partitions_route_inserts() {
    let (_dir, db) = open();
    setup_range(&db);
    exec(
        &db,
        "INSERT INTO events VALUES (1, 10, 'low'), (2, 150, 'high'), (3, 99, 'low2')",
    );
    // 父表能读到全部行。
    assert_eq!(
        rows(&db, "SELECT id FROM events ORDER BY id"),
        vec![
            vec!["1".to_string()],
            vec!["2".to_string()],
            vec!["3".to_string()],
        ]
    );
    // 子表只包含自己的行。
    assert_eq!(
        rows(&db, "SELECT id FROM events_low ORDER BY id"),
        vec![vec!["1".to_string()], vec!["3".to_string()]]
    );
    assert_eq!(
        rows(&db, "SELECT id FROM events_high"),
        vec![vec!["2".to_string()]]
    );
}

#[test]
fn out_of_range_insert_is_rejected() {
    let (_dir, db) = open();
    setup_range(&db);
    assert_eq!(
        state(&db, "INSERT INTO events VALUES (9, 500, 'outside')"),
        "23514"
    );
    // 直接写子表也会被分区边界拦住。
    assert_eq!(
        state(&db, "INSERT INTO events_low VALUES (9, 500, 'outside')"),
        "23514"
    );
    exec(&db, "INSERT INTO events_low VALUES (9, 5, 'inside')");
}

#[test]
fn list_partitions_route_by_value() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE accounts (id BIGINT PRIMARY KEY, region TEXT) PARTITION BY LIST (region)",
    );
    exec(
        &db,
        "CREATE TABLE accounts_cn PARTITION OF accounts FOR VALUES IN ('cn', 'hk')",
    );
    exec(
        &db,
        "CREATE TABLE accounts_eu PARTITION OF accounts FOR VALUES IN ('de')",
    );
    exec(
        &db,
        "INSERT INTO accounts VALUES (1, 'cn'), (2, 'de'), (3, 'hk')",
    );
    assert_eq!(
        rows(&db, "SELECT id FROM accounts_cn ORDER BY id"),
        vec![vec!["1".to_string()], vec!["3".to_string()]]
    );
    assert_eq!(state(&db, "INSERT INTO accounts VALUES (4, 'us')"), "23514");
}

#[test]
fn partition_metadata_is_exposed() {
    let (_dir, db) = open();
    setup_range(&db);
    let kinds = rows(
        &db,
        "SELECT relname, relkind FROM pg_catalog.pg_class WHERE relname IN ('events', 'events_low') ORDER BY relname",
    );
    assert_eq!(
        kinds,
        vec![
            vec!["events".to_string(), "p".to_string()],
            vec!["events_low".to_string(), "r".to_string()],
        ]
    );
    let flags = rows(
        &db,
        "SELECT relispartition, relpartbound FROM pg_catalog.pg_class WHERE relname = 'events_low'",
    );
    assert_eq!(flags[0][0], "t");
    assert!(flags[0][1].contains("FOR VALUES FROM"));

    let inherits = rows(&db, "SELECT COUNT(*) FROM pg_catalog.pg_inherits");
    assert_eq!(inherits[0][0], "2");
}

#[test]
fn truncate_and_drop_handle_partitions() {
    let (_dir, db) = open();
    setup_range(&db);
    exec(&db, "INSERT INTO events VALUES (1, 10, 'a'), (2, 150, 'b')");
    exec(&db, "TRUNCATE events");
    assert_eq!(exec(&db, "SELECT * FROM events").rows.len(), 0);
    assert_eq!(exec(&db, "SELECT * FROM events_low").rows.len(), 0);

    // 父表有子分区时 RESTRICT 拒绝删除，CASCADE 连带删除。
    assert_eq!(state(&db, "DROP TABLE events"), "2BP01");
    exec(&db, "DROP TABLE events CASCADE");
    assert_eq!(state(&db, "SELECT * FROM events_low"), "42P01");
    assert_eq!(state(&db, "SELECT * FROM events"), "42P01");
}

#[test]
fn partitions_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        setup_range(&db);
        exec(&db, "INSERT INTO events VALUES (1, 42, 'x')");
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(
        rows(&db, "SELECT id FROM events"),
        vec![vec!["1".to_string()]]
    );
    exec(&db, "INSERT INTO events VALUES (2, 142, 'y')");
    assert_eq!(
        rows(&db, "SELECT id FROM events_high"),
        vec![vec!["2".to_string()]]
    );
}

#[test]
fn partition_bounds_must_match_parent_kind() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE p (id BIGINT PRIMARY KEY, v BIGINT) PARTITION BY RANGE (v)",
    );
    assert_eq!(
        state(&db, "CREATE TABLE c PARTITION OF p FOR VALUES IN (1)"),
        "42601"
    );
    assert_eq!(
        state(
            &db,
            "CREATE TABLE c PARTITION OF missing FOR VALUES FROM (0) TO (1)"
        ),
        "42P01"
    );
}

#[test]
fn backup_roundtrip_preserves_partitions() {
    let (_dir, source) = open();
    setup_range(&source);
    exec(
        &source,
        "INSERT INTO events VALUES (1, 10, 'a'), (2, 150, 'b')",
    );
    let sql = dayudb::dump(&source).unwrap();
    assert!(sql.contains("PARTITION BY RANGE"), "{sql}");
    assert!(
        sql.contains("PARTITION OF events FOR VALUES FROM (0) TO (100)"),
        "{sql}"
    );

    let (_dir2, target) = open();
    dayudb::restore(&target, &sql).unwrap();
    assert_eq!(
        rows(&target, "SELECT id FROM events ORDER BY id"),
        vec![vec!["1".to_string()], vec!["2".to_string()]]
    );
    // 还原后路由仍然生效。
    exec(&target, "INSERT INTO events VALUES (3, 120, 'c')");
    assert_eq!(
        rows(&target, "SELECT id FROM events_high ORDER BY id"),
        vec![vec!["2".to_string()], vec!["3".to_string()]]
    );
    assert_eq!(
        state(&target, "INSERT INTO events VALUES (4, 999, 'x')"),
        "23514"
    );
}
