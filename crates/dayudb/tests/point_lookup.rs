//! R7：主键点查（避免整表扫描）与索引路径的 RLS 回归。

use dayudb::{Database, QueryResult, Value};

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

fn setup(db: &Database, rows: i64) {
    exec(db, "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)");
    for id in 0..rows {
        exec(db, &format!("INSERT INTO t VALUES ({id}, 'row-{id}')"));
    }
}

#[test]
fn primary_key_select_does_not_scan() {
    let (_dir, db) = open();
    setup(&db, 500);
    let mut session = db.connect();

    let result = session
        .query("SELECT name FROM t WHERE id = 5", &[])
        .unwrap();
    assert_eq!(format(&result), vec![vec!["row-5"]]);
    assert_eq!(session.scan_rows(), 0, "主键点查不应扫描");

    let result = session
        .query("SELECT name FROM t WHERE id = $1", &[Value::BigInt(7)])
        .unwrap();
    assert_eq!(format(&result), vec![vec!["row-7"]]);
    assert_eq!(session.scan_rows(), 0);

    // 不存在的主键：不扫。
    let result = session
        .query("SELECT name FROM t WHERE id = 99999", &[])
        .unwrap();
    assert!(result.rows.is_empty());
    assert_eq!(session.scan_rows(), 0);

    // 非主键过滤回退到扫描。
    let result = session
        .query("SELECT id FROM t WHERE name = 'row-3'", &[])
        .unwrap();
    assert_eq!(format(&result), vec![vec!["3"]]);
    assert!(session.scan_rows() > 0);
}

#[test]
fn primary_key_update_and_delete_do_not_scan() {
    let (_dir, db) = open();
    setup(&db, 300);
    let mut session = db.connect();

    let result = session
        .execute("UPDATE t SET name = 'changed' WHERE id = 42", &[])
        .unwrap();
    assert_eq!(result.affected, 1);
    assert_eq!(session.scan_rows(), 0);

    let result = session.execute("DELETE FROM t WHERE id = 42", &[]).unwrap();
    assert_eq!(result.affected, 1);
    assert_eq!(session.scan_rows(), 0);
    assert!(session
        .query("SELECT id FROM t WHERE id = 42", &[])
        .unwrap()
        .rows
        .is_empty());
}

#[test]
fn composite_primary_key_point_lookup() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE c (a BIGINT, b BIGINT, v TEXT, PRIMARY KEY (a, b))",
    );
    for a in 0..20 {
        for b in 0..10 {
            exec(&db, &format!("INSERT INTO c VALUES ({a}, {b}, 'a{a}b{b}')"));
        }
    }
    let mut session = db.connect();
    // 顺序不同也应命中。
    let result = session
        .query("SELECT v FROM c WHERE b = 3 AND a = 7", &[])
        .unwrap();
    assert_eq!(format(&result), vec![vec!["a7b3"]]);
    assert_eq!(session.scan_rows(), 0);

    let result = session
        .query(
            "SELECT v FROM c WHERE a = $1 AND b = $2",
            &[Value::BigInt(2), Value::BigInt(4)],
        )
        .unwrap();
    assert_eq!(format(&result), vec![vec!["a2b4"]]);
    assert_eq!(session.scan_rows(), 0);
}

#[test]
fn index_path_applies_row_level_security() {
    let (_dir, db) = open();
    exec(&db, "CREATE ROLE alice LOGIN");
    exec(
        &db,
        "CREATE TABLE tenant (id BIGINT PRIMARY KEY, tenant_id BIGINT, name TEXT, payload TEXT)",
    );
    let payload = "x".repeat(400);
    for id in 0..200i64 {
        exec(
            &db,
            &format!(
                "INSERT INTO tenant VALUES ({id}, {}, 'n{id}', '{payload}')",
                id % 2
            ),
        );
    }
    exec(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");
    exec(
        &db,
        "CREATE POLICY p ON tenant FOR SELECT TO alice USING (tenant_id = 1)",
    );
    exec(&db, "GRANT SELECT ON tenant TO alice");
    exec(&db, "CREATE UNIQUE INDEX tenant_name_key ON tenant (name)");
    exec(&db, "ANALYZE tenant");

    // ORDER BY 让查询走物化路径；唯一索引等值 + 统计信息应选 IndexScan。
    let plan = exec(
        &db,
        "EXPLAIN SELECT id FROM tenant WHERE name = 'n4' ORDER BY id",
    );
    let plan_text = format(&plan)
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        plan_text.contains("IndexScan"),
        "expected index scan, got:\n{plan_text}"
    );

    // `n4` 属于 tenant 0：索引能取到行，但 RLS 必须过滤掉。
    let result = db
        .connect_as("alice")
        .query("SELECT id FROM tenant WHERE name = 'n4' ORDER BY id", &[])
        .unwrap();
    assert!(result.rows.is_empty(), "RLS should hide tenant 0 rows");

    // `n3` 属于 tenant 1：可见。
    let result = db
        .connect_as("alice")
        .query("SELECT id FROM tenant WHERE name = 'n3' ORDER BY id", &[])
        .unwrap();
    assert_eq!(format(&result), vec![vec!["3"]]);
}
