//! M5e：`RETURNING` 与 `INSERT ... ON CONFLICT`。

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
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT, score BIGINT DEFAULT 0)",
    );
}

// ---------------------------------------------------------------------------
// RETURNING
// ---------------------------------------------------------------------------

#[test]
fn insert_returning_rows_and_columns() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        "INSERT INTO t VALUES (1, 'a', 10), (2, 'b', 20) RETURNING id, name",
    );
    assert_eq!(result.affected, 2);
    assert_eq!(
        result
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>(),
        vec!["id", "name"]
    );
    assert_eq!(
        format(&result),
        vec![
            vec!["1".to_string(), "a".to_string()],
            vec!["2".to_string(), "b".to_string()],
        ]
    );
}

#[test]
fn insert_returning_star_and_expressions() {
    let (_dir, db) = open();
    setup(&db);
    let star = exec(&db, "INSERT INTO t VALUES (1, 'a', 10) RETURNING *");
    assert_eq!(
        format(&star),
        vec![vec!["1".to_string(), "a".to_string(), "10".to_string()]]
    );
    let computed = exec(
        &db,
        "INSERT INTO t VALUES (2, 'b', 20) RETURNING id * 10, score + 1 AS next_score",
    );
    assert_eq!(
        format(&computed),
        vec![vec!["20".to_string(), "21".to_string()]]
    );
    assert_eq!(computed.columns[1].name, "next_score");
}

#[test]
fn update_and_delete_returning() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "INSERT INTO t VALUES (1, 'a', 10), (2, 'b', 20)");

    let updated = exec(
        &db,
        "UPDATE t SET score = score + 5 WHERE id = 1 RETURNING id, score",
    );
    assert_eq!(updated.affected, 1);
    assert_eq!(
        format(&updated),
        vec![vec!["1".to_string(), "15".to_string()]]
    );

    let deleted = exec(&db, "DELETE FROM t WHERE id = 2 RETURNING id, name");
    assert_eq!(deleted.affected, 1);
    assert_eq!(
        format(&deleted),
        vec![vec!["2".to_string(), "b".to_string()]]
    );
}

#[test]
fn plain_dml_returns_no_rows() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(&db, "INSERT INTO t VALUES (1, 'a', 0)");
    assert!(result.rows.is_empty());
    assert!(result.columns.is_empty());
    assert_eq!(result.affected, 1);
}

// ---------------------------------------------------------------------------
// ON CONFLICT
// ---------------------------------------------------------------------------

#[test]
fn on_conflict_do_nothing_skips_duplicates() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "INSERT INTO t VALUES (1, 'a', 10)");
    let result = exec(
        &db,
        "INSERT INTO t VALUES (1, 'b', 20) ON CONFLICT DO NOTHING",
    );
    assert_eq!(result.affected, 0);
    assert_eq!(
        format(&exec(&db, "SELECT name, score FROM t")),
        vec![vec!["a".to_string(), "10".to_string()]]
    );

    // 部分冲突：保留成功行，跳过冲突行。
    let mixed = exec(
        &db,
        "INSERT INTO t VALUES (1, 'dup', 0), (2, 'new', 30) ON CONFLICT DO NOTHING",
    );
    assert_eq!(mixed.affected, 1);
    assert_eq!(
        format(&exec(&db, "SELECT name FROM t ORDER BY id")),
        vec![vec!["a".to_string()], vec!["new".to_string()]]
    );
}

#[test]
fn on_conflict_without_clause_still_errors() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "INSERT INTO t VALUES (1, 'a', 10)");
    assert_eq!(state(&db, "INSERT INTO t VALUES (1, 'b', 20)"), "23505");
}

#[test]
fn on_conflict_do_update_overwrites_row() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "INSERT INTO t VALUES (1, 'a', 10)");
    let result = exec(
        &db,
        "INSERT INTO t VALUES (1, 'b', 20) ON CONFLICT (id) DO UPDATE SET name = excluded.name, score = excluded.score RETURNING id, name, score",
    );
    assert_eq!(result.affected, 1);
    assert_eq!(
        format(&result),
        vec![vec!["1".to_string(), "b".to_string(), "20".to_string()]]
    );
    assert_eq!(
        format(&exec(&db, "SELECT name, score FROM t")),
        vec![vec!["b".to_string(), "20".to_string()]]
    );
}

#[test]
fn on_conflict_do_update_can_use_existing_values() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "INSERT INTO t VALUES (1, 'a', 10)");
    exec(
        &db,
        "INSERT INTO t VALUES (1, 'b', 20) ON CONFLICT (id) DO UPDATE SET score = t.score + excluded.score",
    );
    assert_eq!(
        format(&exec(&db, "SELECT score FROM t")),
        vec![vec!["30".to_string()]]
    );
}

#[test]
fn on_conflict_do_update_with_where_filter() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "INSERT INTO t VALUES (1, 'a', 10)");
    // 条件不满足：保留原行。
    let skipped = exec(
        &db,
        "INSERT INTO t VALUES (1, 'b', 20) ON CONFLICT (id) DO UPDATE SET name = excluded.name WHERE t.score > 100",
    );
    assert_eq!(skipped.affected, 0);
    assert_eq!(
        format(&exec(&db, "SELECT name FROM t")),
        vec![vec!["a".to_string()]]
    );
    // 条件满足：更新。
    exec(
        &db,
        "INSERT INTO t VALUES (1, 'b', 20) ON CONFLICT (id) DO UPDATE SET name = excluded.name WHERE t.score < 100",
    );
    assert_eq!(
        format(&exec(&db, "SELECT name FROM t")),
        vec![vec!["b".to_string()]]
    );
}

#[test]
fn on_conflict_on_unique_constraint() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE u (id BIGINT PRIMARY KEY, code TEXT UNIQUE, note TEXT)",
    );
    exec(&db, "INSERT INTO u VALUES (1, 'x', 'first')");
    let result = exec(
        &db,
        "INSERT INTO u VALUES (2, 'x', 'second') ON CONFLICT (code) DO UPDATE SET note = excluded.note",
    );
    assert_eq!(result.affected, 1);
    assert_eq!(
        format(&exec(&db, "SELECT id, code, note FROM u")),
        vec![vec!["1".to_string(), "x".to_string(), "second".to_string()]]
    );
}

#[test]
fn on_conflict_on_unique_index() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE i (id BIGINT PRIMARY KEY, code TEXT)");
    exec(&db, "CREATE UNIQUE INDEX i_code ON i (code)");
    exec(&db, "INSERT INTO i VALUES (1, 'x')");
    exec(
        &db,
        "INSERT INTO i VALUES (2, 'x') ON CONFLICT DO UPDATE SET id = excluded.id",
    );
    assert_eq!(
        format(&exec(&db, "SELECT id, code FROM i")),
        vec![vec!["2".to_string(), "x".to_string()]]
    );
}

#[test]
fn on_conflict_update_validates_constraints() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE v (id BIGINT PRIMARY KEY, n BIGINT, CHECK (n > 0))",
    );
    exec(&db, "INSERT INTO v VALUES (1, 5)");
    assert_eq!(
        state(
            &db,
            "INSERT INTO v VALUES (1, -1) ON CONFLICT (id) DO UPDATE SET n = excluded.n"
        ),
        "23514"
    );
    // 失败后原行不变。
    assert_eq!(
        format(&exec(&db, "SELECT n FROM v")),
        vec![vec!["5".to_string()]]
    );
}

#[test]
fn on_conflict_is_atomic_within_transaction() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "INSERT INTO t VALUES (1, 'a', 10)");

    let mut session = db.connect();
    session.execute("BEGIN", &[]).unwrap();
    session
        .execute(
            "INSERT INTO t VALUES (1, 'b', 20) ON CONFLICT (id) DO UPDATE SET name = excluded.name",
            &[],
        )
        .unwrap();
    session.execute("ROLLBACK", &[]).unwrap();
    assert_eq!(
        format(&exec(&db, "SELECT name FROM t")),
        vec![vec!["a".to_string()]]
    );
}
