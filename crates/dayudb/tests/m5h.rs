//! M5h：生成列与物化视图。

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

fn format(result: &QueryResult) -> Vec<Vec<String>> {
    result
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

// ---------------------------------------------------------------------------
// 生成列
// ---------------------------------------------------------------------------

#[test]
fn generated_columns_are_computed_on_insert_and_update() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, price BIGINT, qty BIGINT, total BIGINT GENERATED ALWAYS AS (price * qty) STORED)",
    );
    exec(&db, "INSERT INTO t (id, price, qty) VALUES (1, 10, 3)");
    assert_eq!(
        format(&exec(&db, "SELECT total FROM t")),
        vec![vec!["30".to_string()]]
    );
    exec(&db, "UPDATE t SET qty = 5 WHERE id = 1");
    assert_eq!(
        format(&exec(&db, "SELECT total FROM t")),
        vec![vec!["50".to_string()]]
    );
}

#[test]
fn generated_columns_cannot_be_written() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, price BIGINT, total BIGINT GENERATED ALWAYS AS (price * 2) STORED)",
    );
    assert_eq!(
        state(&db, "INSERT INTO t (id, price, total) VALUES (1, 10, 99)"),
        "428C9"
    );
    assert_eq!(state(&db, "UPDATE t SET total = 1"), "428C9");
    exec(&db, "INSERT INTO t (id, price) VALUES (1, 10)");
    assert_eq!(state(&db, "UPDATE t SET total = 1 WHERE id = 1"), "428C9");
}

#[test]
fn generated_column_can_reference_null() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, a BIGINT, doubled BIGINT GENERATED ALWAYS AS (a * 2) STORED)",
    );
    exec(&db, "INSERT INTO t (id, a) VALUES (1, NULL)");
    assert_eq!(
        format(&exec(&db, "SELECT doubled FROM t")),
        vec![vec!["NULL".to_string()]]
    );
}

// ---------------------------------------------------------------------------
// 物化视图
// ---------------------------------------------------------------------------

fn setup_matview(db: &Database) {
    exec(db, "CREATE TABLE t (id BIGINT PRIMARY KEY, amount BIGINT)");
    exec(db, "INSERT INTO t VALUES (1, 10), (2, 20)");
    exec(
        db,
        "CREATE MATERIALIZED VIEW big AS SELECT id, amount FROM t WHERE amount >= 15",
    );
}

#[test]
fn materialized_view_snapshots_data() {
    let (_dir, db) = open();
    setup_matview(&db);
    assert_eq!(
        format(&exec(&db, "SELECT id, amount FROM big")),
        vec![vec!["2".to_string(), "20".to_string()]]
    );
    // 基表变化不会自动反映。
    exec(&db, "INSERT INTO t VALUES (3, 30)");
    assert_eq!(exec(&db, "SELECT id FROM big").rows.len(), 1);
    // REFRESH 之后才可见。
    exec(&db, "REFRESH MATERIALIZED VIEW big");
    assert_eq!(
        format(&exec(&db, "SELECT id FROM big ORDER BY id")),
        vec![vec!["2".to_string()], vec!["3".to_string()]]
    );
}

#[test]
fn materialized_view_metadata_and_drop() {
    let (_dir, db) = open();
    setup_matview(&db);
    let meta = exec(
        &db,
        "SELECT matviewname, ispopulated FROM pg_catalog.pg_matviews",
    );
    assert_eq!(
        format(&meta),
        vec![vec!["big".to_string(), "t".to_string()]]
    );
    let kinds = exec(
        &db,
        "SELECT relname, relkind FROM pg_catalog.pg_class WHERE relname = 'big'",
    );
    assert_eq!(
        format(&kinds),
        vec![vec!["big".to_string(), "m".to_string()]]
    );
    exec(&db, "DROP MATERIALIZED VIEW big");
    assert_eq!(state(&db, "SELECT * FROM big"), "42P01");
    exec(&db, "DROP MATERIALIZED VIEW IF EXISTS big");
    assert_eq!(state(&db, "DROP MATERIALIZED VIEW big"), "42P01");
}

#[test]
fn materialized_view_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        setup_matview(&db);
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(
        format(&exec(&db, "SELECT id FROM big")),
        vec![vec!["2".to_string()]]
    );
    exec(&db, "REFRESH MATERIALIZED VIEW big");
    assert_eq!(exec(&db, "SELECT id FROM big").rows.len(), 1);
}

#[test]
fn materialized_view_alias_columns_and_conflicts() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, amount BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, 10)");
    exec(
        &db,
        "CREATE MATERIALIZED VIEW m (key, value) AS SELECT id, amount FROM t",
    );
    assert_eq!(
        format(&exec(&db, "SELECT key, value FROM m")),
        vec![vec!["1".to_string(), "10".to_string()]]
    );
    assert_eq!(
        state(&db, "CREATE MATERIALIZED VIEW m AS SELECT id FROM t"),
        "42P07"
    );
    exec(
        &db,
        "CREATE MATERIALIZED VIEW IF NOT EXISTS m AS SELECT id FROM t",
    );
}
