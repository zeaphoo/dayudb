//! M6：逻辑备份与恢复。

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

fn build_sample(db: &Database) {
    exec(db, "CREATE ROLE alice LOGIN");
    exec(db, "CREATE SEQUENCE counter START WITH 5 INCREMENT BY 2");
    exec(
        db,
        "CREATE TABLE parent (id BIGINT PRIMARY KEY, code TEXT UNIQUE, note TEXT DEFAULT 'n/a')",
    );
    exec(
        db,
        "CREATE TABLE child (id BIGINT PRIMARY KEY, parent_id BIGINT, amount NUMERIC(10,2), note TEXT, CHECK (amount >= 0))",
    );
    exec(
        db,
        "ALTER TABLE child ADD CONSTRAINT child_parent_fkey FOREIGN KEY (parent_id) REFERENCES parent (id) ON DELETE CASCADE",
    );
    exec(db, "CREATE INDEX child_amount ON child (amount DESC)");
    exec(
        db,
        "CREATE VIEW big_child AS SELECT id, amount FROM child WHERE amount > 10",
    );
    exec(
        db,
        "INSERT INTO parent VALUES (1, 'x', 'first'), (2, 'y', DEFAULT)",
    );
    exec(
        db,
        "INSERT INTO child VALUES (10, 1, 12.50, 'a''b'), (11, 2, 3.00, NULL)",
    );
    exec(db, "ALTER TABLE child ENABLE ROW LEVEL SECURITY");
    exec(
        db,
        "CREATE POLICY child_amount_policy ON child USING (amount >= 10)",
    );
    exec(db, "GRANT SELECT ON parent TO alice");
    exec(db, "ALTER TABLE parent OWNER TO alice");
}

#[test]
fn dump_contains_schema_and_data() {
    let (_dir, db) = open();
    build_sample(&db);
    let sql = dayudb::dump(&db).unwrap();
    assert!(sql.contains("CREATE TABLE parent"));
    assert!(sql.contains("PRIMARY KEY (id)"));
    assert!(sql.contains("CONSTRAINT child_parent_fkey FOREIGN KEY"));
    assert!(sql.contains("ON DELETE CASCADE"));
    assert!(sql.contains("CREATE UNIQUE INDEX") || sql.contains("CREATE INDEX child_amount"));
    assert!(sql.contains("CREATE VIEW big_child AS"));
    assert!(sql.contains("CREATE SEQUENCE counter"));
    assert!(sql.contains("ALTER TABLE child ENABLE ROW LEVEL SECURITY"));
    assert!(sql.contains("CREATE POLICY child_amount_policy ON child"));
    assert!(sql.contains("GRANT SELECT ON parent TO alice"));
    assert!(sql.contains("ALTER TABLE parent OWNER TO alice"));
    assert!(sql.contains("'a''b'"), "转义单引号应保留：{sql}");
    assert!(sql.contains("12.50"), "numeric 标度应保留");
}

#[test]
fn restore_roundtrip_preserves_data_and_behaviour() {
    let (_dir, source) = open();
    build_sample(&source);
    let sql = dayudb::dump(&source).unwrap();

    let (_dir2, target) = open();
    dayudb::restore(&target, &sql).unwrap();

    assert_eq!(
        format(&exec(
            &target,
            "SELECT id, code, note FROM parent ORDER BY id"
        )),
        vec![
            vec!["1".to_string(), "x".to_string(), "first".to_string()],
            vec!["2".to_string(), "y".to_string(), "n/a".to_string()],
        ]
    );
    assert_eq!(
        format(&exec(
            &target,
            "SELECT id, amount, note FROM child ORDER BY id"
        )),
        vec![
            vec!["10".to_string(), "12.50".to_string(), "a'b".to_string()],
            vec!["11".to_string(), "3.00".to_string(), "NULL".to_string()],
        ]
    );

    // 约束、索引、外键、RLS、权限、序列、视图都应还原。
    assert_eq!(
        target
            .connect()
            .execute("INSERT INTO child VALUES (12, 99, 1, 'x')", &[])
            .unwrap_err()
            .sqlstate(),
        "23503"
    );
    assert_eq!(
        format(&exec(&target, "SELECT id FROM big_child")),
        vec![vec!["10".to_string()]]
    );
    assert_eq!(
        format(&exec(&target, "SELECT nextval('counter')")),
        vec![vec!["5".to_string()]]
    );
    assert_eq!(
        target
            .connect_as("alice")
            .execute("SELECT * FROM parent", &[])
            .unwrap()
            .rows
            .len(),
        2
    );
    // 属主 alice 可以写 parent，但对 child 没有权限。
    exec(&target, "INSERT INTO parent VALUES (9, 'z', 'x')");
    assert_eq!(
        target
            .connect_as("alice")
            .execute("INSERT INTO child VALUES (13, 1, 20, 'x')", &[])
            .unwrap_err()
            .sqlstate(),
        "42501"
    );
    // RLS 策略生效：非属主 alice 只看到 amount >= 10 的行。
    exec(&target, "GRANT SELECT ON child TO alice");
    assert_eq!(
        format(
            &target
                .connect_as("alice")
                .execute("SELECT id FROM child", &[])
                .unwrap()
        ),
        vec![vec!["10".to_string()]]
    );

    // 外键级联仍然生效。
    exec(&target, "DELETE FROM parent WHERE id = 1");
    assert_eq!(
        format(&exec(&target, "SELECT id FROM child ORDER BY id")),
        vec![vec!["11".to_string()]]
    );
}

#[test]
fn restore_is_atomic() {
    let (_dir, db) = open();
    let sql = "CREATE TABLE t (id BIGINT PRIMARY KEY);\nINSERT INTO t VALUES (1);\nINSERT INTO missing VALUES (1);\n";
    let error = dayudb::restore(&db, sql).unwrap_err();
    assert!(error.to_string().contains("restore failed"));
    // 整体回滚：t 不存在。
    assert_eq!(
        db.connect()
            .execute("SELECT * FROM t", &[])
            .unwrap_err()
            .sqlstate(),
        "42P01"
    );
}

#[test]
fn dump_then_restore_within_same_database_fails_cleanly() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO t VALUES (1)");
    let sql = dayudb::dump(&db).unwrap();
    // 同一库再恢复一次：建表冲突，整份脚本回滚，原数据保留。
    assert!(dayudb::restore(&db, &sql).is_err());
    assert_eq!(
        format(&exec(&db, "SELECT id FROM t")),
        vec![vec!["1".to_string()]]
    );
}
#[test]
fn monitoring_views_report_activity_and_row_counts() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO t VALUES (1), (2)");

    let tables = exec(
        &db,
        "SELECT relname, n_live_tup FROM pg_catalog.pg_stat_user_tables WHERE relname = 't'",
    );
    assert_eq!(
        format(&tables),
        vec![vec!["t".to_string(), "2".to_string()]]
    );

    // 测试并行执行，只断言「本会话自己的 pid」，避免受其它用例打扰。
    let mut first = db.connect();
    let mut second = db.connect_as("alice");
    let second_pid = second.pid();
    second.execute("SELECT 2", &[]).unwrap();

    let mine = first
        .execute(
            "SELECT usename, state FROM pg_catalog.pg_stat_activity WHERE pid = $1",
            &[dayudb::Value::BigInt(first.pid())],
        )
        .unwrap();
    assert_eq!(
        format(&mine),
        vec![vec!["dayudb".to_string(), "active".to_string()]]
    );

    let other = first
        .execute(
            "SELECT usename, state FROM pg_catalog.pg_stat_activity WHERE pid = $1",
            &[dayudb::Value::BigInt(second_pid)],
        )
        .unwrap();
    assert_eq!(
        format(&other),
        vec![vec!["alice".to_string(), "idle".to_string()]]
    );

    drop(second);
    let gone = first
        .execute(
            "SELECT COUNT(*) FROM pg_catalog.pg_stat_activity WHERE pid = $1",
            &[dayudb::Value::BigInt(second_pid)],
        )
        .unwrap();
    assert_eq!(gone.rows[0][0].format(), "0");
}
