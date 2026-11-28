//! M3b：采样 ANALYZE、MCV 与等深直方图。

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

fn plan(db: &Database, sql: &str) -> String {
    exec(db, sql)
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn analyze_sampling_and_mcv_are_recorded() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, bucket BIGINT)");
    // 3000 行，bucket 高度倾斜：95% 是 1。
    let mut session = db.connect();
    session.execute("BEGIN", &[]).unwrap();
    for id in 0..3000 {
        let bucket = if id % 20 == 0 { id % 7 + 2 } else { 1 };
        session
            .execute(&format!("INSERT INTO t VALUES ({id}, {bucket})"), &[])
            .unwrap();
    }
    session.execute("COMMIT", &[]).unwrap();
    exec(&db, "ANALYZE t");

    // 计划里应能看到 MCV 带来的高选择率（1 覆盖 95% 的行）。
    let text = plan(&db, "EXPLAIN SELECT * FROM t WHERE bucket = 1");
    assert!(text.contains("rows="), "{text}");
    let rows: f64 = text
        .split("rows=")
        .nth(1)
        .and_then(|rest| rest.split([',', ')']).next())
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0.0);
    assert!(
        (2500.0..=3050.0).contains(&rows),
        "expect ~95% rows for the MCV value, got {rows}"
    );

    // 非 MCV 值应显著更少。
    let rare = plan(&db, "EXPLAIN SELECT * FROM t WHERE bucket = 42");
    let rare_rows: f64 = rare
        .split("rows=")
        .nth(1)
        .and_then(|rest| rest.split([',', ')']).next())
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0.0);
    assert!(
        rare_rows < rows,
        "rare value estimate {rare_rows} !< {rows}"
    );
}

#[test]
fn histogram_improves_range_estimates() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    let mut session = db.connect();
    session.execute("BEGIN", &[]).unwrap();
    for id in 0..1000 {
        session
            .execute(&format!("INSERT INTO t VALUES ({id})"), &[])
            .unwrap();
    }
    session.execute("COMMIT", &[]).unwrap();
    exec(&db, "ANALYZE t");

    let text = plan(&db, "EXPLAIN SELECT * FROM t WHERE id < 500");
    let rows: f64 = text
        .split("rows=")
        .nth(1)
        .and_then(|rest| rest.split([',', ')']).next())
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0.0);
    assert!(
        (200.0..=800.0).contains(&rows),
        "half-range estimate should be near 500, got {rows}"
    );
}

#[test]
fn stats_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)");
        exec(&db, "INSERT INTO t VALUES (1, 7), (2, 7), (3, 9)");
        exec(&db, "ANALYZE t");
    }
    let db = Database::open(dir.path()).unwrap();
    let text = plan(&db, "EXPLAIN SELECT * FROM t WHERE v = 7");
    assert!(text.contains("rows="), "{text}");
}
