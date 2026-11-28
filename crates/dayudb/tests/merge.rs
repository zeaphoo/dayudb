//! M5f：`MERGE`。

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

fn setup(db: &Database) {
    exec(
        db,
        "CREATE TABLE target (id BIGINT PRIMARY KEY, amount BIGINT)",
    );
    exec(db, "INSERT INTO target VALUES (1, 10), (2, 20)");
    exec(
        db,
        "CREATE TABLE source (id BIGINT PRIMARY KEY, amount BIGINT)",
    );
    exec(db, "INSERT INTO source VALUES (2, 200), (3, 300)");
}

#[test]
fn merge_updates_matched_and_inserts_missing() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        "MERGE INTO target t USING source s ON t.id = s.id
         WHEN MATCHED THEN UPDATE SET amount = s.amount
         WHEN NOT MATCHED THEN INSERT (id, amount) VALUES (s.id, s.amount)",
    );
    assert_eq!(result.affected, 2);
    assert_eq!(
        format(&exec(&db, "SELECT id, amount FROM target ORDER BY id")),
        vec![
            vec!["1".to_string(), "10".to_string()],
            vec!["2".to_string(), "200".to_string()],
            vec!["3".to_string(), "300".to_string()],
        ]
    );
}

#[test]
fn merge_supports_update_only() {
    let (_dir, db) = open();
    setup(&db);
    exec(
        &db,
        "MERGE INTO target t USING source s ON t.id = s.id WHEN MATCHED THEN UPDATE SET amount = t.amount + s.amount",
    );
    assert_eq!(
        format(&exec(&db, "SELECT id, amount FROM target ORDER BY id")),
        vec![
            vec!["1".to_string(), "10".to_string()],
            vec!["2".to_string(), "220".to_string()],
        ]
    );
}

#[test]
fn merge_supports_insert_only() {
    let (_dir, db) = open();
    setup(&db);
    exec(
        &db,
        "MERGE INTO target t USING source s ON t.id = s.id
         WHEN NOT MATCHED THEN INSERT (id, amount) VALUES (s.id, s.amount)",
    );
    assert_eq!(
        format(&exec(&db, "SELECT id FROM target ORDER BY id")),
        vec![
            vec!["1".to_string()],
            vec!["2".to_string()],
            vec!["3".to_string()],
        ]
    );
}

#[test]
fn merge_with_subquery_source() {
    let (_dir, db) = open();
    setup(&db);
    exec(
        &db,
        "MERGE INTO target t USING (SELECT id, amount * 2 AS amount FROM source) s ON t.id = s.id
         WHEN MATCHED THEN UPDATE SET amount = s.amount",
    );
    assert_eq!(
        format(&exec(&db, "SELECT id, amount FROM target ORDER BY id")),
        vec![
            vec!["1".to_string(), "10".to_string()],
            vec!["2".to_string(), "400".to_string()],
        ]
    );
}

#[test]
fn merge_validates_constraints() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE target (id BIGINT PRIMARY KEY, amount BIGINT, CHECK (amount >= 0))",
    );
    exec(&db, "INSERT INTO target VALUES (1, 10)");
    exec(
        &db,
        "CREATE TABLE source (id BIGINT PRIMARY KEY, amount BIGINT)",
    );
    exec(&db, "INSERT INTO source VALUES (1, -5)");
    assert_eq!(
        state(
            &db,
            "MERGE INTO target t USING source s ON t.id = s.id WHEN MATCHED THEN UPDATE SET amount = s.amount"
        ),
        "23514"
    );
    assert_eq!(
        format(&exec(&db, "SELECT amount FROM target")),
        vec![vec!["10".to_string()]]
    );
}

#[test]
fn merge_requires_when_clause() {
    let (_dir, db) = open();
    setup(&db);
    assert_eq!(
        state(&db, "MERGE INTO target t USING source s ON t.id = s.id"),
        "42601"
    );
}
