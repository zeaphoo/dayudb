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

fn plan_text(result: &QueryResult) -> String {
    result
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n")
}

fn setup(db: &Database) {
    exec(
        db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, age BIGINT, name TEXT)",
    );
    for id in 0..1000 {
        exec(
            db,
            &format!(
                "INSERT INTO t VALUES ({id}, {}, 'name{}')",
                id % 10,
                id % 50
            ),
        );
    }
    exec(db, "CREATE INDEX t_age ON t (age)");
    exec(db, "CREATE INDEX t_id ON t (id)");
}

#[test]
fn analyze_and_cost_based_access_paths() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "ANALYZE t");

    let plan = plan_text(&exec(&db, "EXPLAIN SELECT * FROM t WHERE id = 1"));
    assert!(plan.contains("rows="), "{plan}");
    assert!(plan.contains("cost="), "{plan}");
    assert!(plan.contains("IndexScan"), "{plan}");

    let plan = plan_text(&exec(&db, "EXPLAIN SELECT * FROM t WHERE age >= 0"));
    assert!(plan.contains("SeqScan"), "{plan}");
}

#[test]
fn analyze_all_tables_and_persistence() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        exec(&db, "CREATE TABLE a (id BIGINT PRIMARY KEY)");
        exec(&db, "CREATE TABLE b (id BIGINT PRIMARY KEY)");
        exec(&db, "INSERT INTO a VALUES (1), (2)");
        exec(&db, "INSERT INTO b VALUES (1)");
        exec(&db, "ANALYZE");
        let plan = plan_text(&exec(&db, "EXPLAIN SELECT * FROM a WHERE id = 1"));
        assert!(plan.contains("rows="), "{plan}");
    }
    {
        let db = Database::open(dir.path()).unwrap();
        let plan = plan_text(&exec(&db, "EXPLAIN SELECT * FROM a WHERE id = 1"));
        assert!(plan.contains("rows="), "{plan}");
        assert!(!plan.contains("no stats"), "{plan}");
    }
}

#[test]
fn explain_analyze_actuals() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "ANALYZE t");
    let result = exec(&db, "EXPLAIN ANALYZE SELECT * FROM t WHERE id = 1");
    let text = plan_text(&result);
    assert!(text.contains("actual rows=1"), "{text}");
    assert!(text.contains("time="), "{text}");

    let error = db
        .connect()
        .execute("EXPLAIN ANALYZE INSERT INTO t VALUES (9999, 1, 'x')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
    let result = exec(&db, "SELECT * FROM t WHERE id = 9999");
    assert!(result.rows.is_empty());
}

#[test]
fn analyze_errors() {
    let (_dir, db) = open();
    let error = db.connect().execute("ANALYZE missing", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42P01");
    let error = db.connect().execute("ANALYZE t extra", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
}

#[test]
fn explain_does_not_execute() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    let plan = plan_text(&exec(&db, "EXPLAIN INSERT INTO t VALUES (1)"));
    assert!(plan.contains("Insert"), "{plan}");
    assert!(exec(&db, "SELECT * FROM t").rows.is_empty());
}

#[test]
fn plan_cache_invalidated_by_ddl() {
    let (_dir, db) = open();
    setup(&db);
    exec(&db, "ANALYZE t");
    let first = exec(&db, "SELECT * FROM t WHERE age = 3");
    let second = exec(&db, "SELECT * FROM t WHERE age = 3");
    assert_eq!(first, second);

    exec(&db, "CREATE INDEX t_name ON t (name)");
    let plan = plan_text(&exec(&db, "EXPLAIN SELECT * FROM t WHERE name = 'name3'"));
    assert!(plan.contains("rows="), "{plan}");
    let result = exec(&db, "SELECT * FROM t WHERE name = 'name3'");
    assert_eq!(result.rows.len(), 20);
}
