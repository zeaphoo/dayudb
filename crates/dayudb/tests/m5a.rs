//! M5a：`TRUNCATE` 与 `ALTER TABLE` 的行为与错误码。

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

fn count(db: &Database, table: &str) -> i64 {
    let result = exec(db, &format!("SELECT COUNT(*) FROM {table}"));
    result.rows[0][0].format().parse().unwrap()
}

// ---------------------------------------------------------------------------
// TRUNCATE
// ---------------------------------------------------------------------------

#[test]
fn truncate_clears_rows_and_keeps_indexes() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)");
    exec(&db, "CREATE INDEX t_name_idx ON t (name)");
    exec(&db, "INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c')");

    let result = exec(&db, "TRUNCATE TABLE t");
    assert_eq!(result.affected, 3);
    assert_eq!(count(&db, "t"), 0);

    // 索引定义仍在，且新插入的行能被索引扫描命中。
    let indexes = exec(
        &db,
        "SELECT relname FROM pg_catalog.pg_class WHERE relname = 't_name_idx'",
    );
    assert_eq!(format(&indexes), vec![vec!["t_name_idx".to_string()]]);

    exec(&db, "INSERT INTO t VALUES (4, 'd')");
    let hit = exec(&db, "SELECT id FROM t WHERE name = 'd'");
    assert_eq!(format(&hit), vec![vec!["4".to_string()]]);

    // 旧索引条目已清理，按旧值查询应为空。
    let miss = exec(&db, "SELECT id FROM t WHERE name = 'a'");
    assert!(miss.rows.is_empty());
}

#[test]
fn truncate_multiple_tables_reports_total_rows() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE a (id BIGINT PRIMARY KEY)");
    exec(&db, "CREATE TABLE b (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO a VALUES (1), (2)");
    exec(&db, "INSERT INTO b VALUES (1)");

    let result = exec(&db, "TRUNCATE a, b");
    assert_eq!(result.affected, 3);
    assert_eq!(count(&db, "a"), 0);
    assert_eq!(count(&db, "b"), 0);
}

#[test]
fn truncate_missing_table_returns_42p01() {
    let (_dir, db) = open();
    assert_eq!(state(&db, "TRUNCATE TABLE missing"), "42P01");
}

#[test]
fn truncate_can_be_rolled_back() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO t VALUES (1)");

    let mut session = db.connect();
    session.execute("BEGIN", &[]).unwrap();
    session.execute("TRUNCATE t", &[]).unwrap();
    assert_eq!(
        session.execute("SELECT COUNT(*) FROM t", &[]).unwrap().rows[0][0].format(),
        "0"
    );
    session.execute("ROLLBACK", &[]).unwrap();
    assert_eq!(count(&db, "t"), 1);
}

// ---------------------------------------------------------------------------
// RENAME
// ---------------------------------------------------------------------------

#[test]
fn rename_table_keeps_rows_and_index() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE a (id BIGINT PRIMARY KEY, name TEXT)");
    exec(&db, "CREATE INDEX a_name_idx ON a (name)");
    exec(&db, "INSERT INTO a VALUES (1, 'x'), (2, 'y')");

    exec(&db, "ALTER TABLE a RENAME TO b");

    assert_eq!(count(&db, "b"), 2);
    assert_eq!(state(&db, "SELECT * FROM a"), "42P01");

    // 索引随表改名：定义与条目都还能用。
    let hit = exec(&db, "SELECT id FROM b WHERE name = 'y'");
    assert_eq!(format(&hit), vec![vec!["2".to_string()]]);
    let index_table = exec(
        &db,
        "SELECT relname FROM pg_catalog.pg_class WHERE relname = 'a_name_idx'",
    );
    assert_eq!(format(&index_table), vec![vec!["a_name_idx".to_string()]]);

    // 改名后仍可正常写入。
    exec(&db, "INSERT INTO b VALUES (3, 'z')");
    assert_eq!(count(&db, "b"), 3);
}

#[test]
fn rename_table_conflict_returns_42p07() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE a (id BIGINT PRIMARY KEY)");
    exec(&db, "CREATE TABLE b (id BIGINT PRIMARY KEY)");
    assert_eq!(state(&db, "ALTER TABLE a RENAME TO b"), "42P07");
    assert_eq!(count(&db, "a"), 0);
}

#[test]
fn rename_column_updates_constraints_and_indexes() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, age BIGINT, note TEXT, CHECK (age >= 0))",
    );
    exec(&db, "CREATE INDEX t_age_idx ON t (age)");
    exec(&db, "INSERT INTO t VALUES (1, 5, 'ok')");

    exec(&db, "ALTER TABLE t RENAME COLUMN age TO years");

    // 新列名可读写，旧列名不再存在。
    assert_eq!(
        format(&exec(&db, "SELECT years FROM t")),
        vec![vec!["5".to_string()]]
    );
    assert_eq!(state(&db, "SELECT age FROM t"), "42703");

    // CHECK 表达式被重写，仍对新列名生效。
    let violation = db
        .connect()
        .execute("INSERT INTO t VALUES (2, -1, 'bad')", &[]);
    assert_eq!(violation.unwrap_err().sqlstate(), "23514");

    // 索引仍可用。
    let hit = exec(&db, "SELECT id FROM t WHERE years = 5");
    assert_eq!(format(&hit), vec![vec!["1".to_string()]]);
}

#[test]
fn rename_column_conflict_returns_42701() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, a BIGINT, b BIGINT)",
    );
    assert_eq!(state(&db, "ALTER TABLE t RENAME COLUMN a TO b"), "42701");
    assert_eq!(
        state(&db, "ALTER TABLE t RENAME COLUMN missing TO c"),
        "42703"
    );
}

// ---------------------------------------------------------------------------
// ADD / DROP COLUMN
// ---------------------------------------------------------------------------

#[test]
fn add_column_backfills_default() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)");
    exec(&db, "INSERT INTO t VALUES (1, 'a'), (2, 'b')");

    exec(&db, "ALTER TABLE t ADD COLUMN score BIGINT DEFAULT 0");

    assert_eq!(
        format(&exec(&db, "SELECT id, score FROM t ORDER BY id")),
        vec![
            vec!["1".to_string(), "0".to_string()],
            vec!["2".to_string(), "0".to_string()],
        ]
    );

    // 新插入的行省略该列时取默认值。
    exec(&db, "INSERT INTO t (id, name) VALUES (3, 'c')");
    assert_eq!(
        format(&exec(&db, "SELECT score FROM t WHERE id = 3")),
        vec![vec!["0".to_string()]]
    );

    // 显式指定新列。
    exec(&db, "INSERT INTO t VALUES (4, 'd', 9)");
    assert_eq!(
        format(&exec(&db, "SELECT score FROM t WHERE id = 4")),
        vec![vec!["9".to_string()]]
    );
}

#[test]
fn add_column_without_default_is_null() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO t VALUES (1)");
    exec(&db, "ALTER TABLE t ADD COLUMN note TEXT");
    assert_eq!(
        format(&exec(&db, "SELECT note FROM t")),
        vec![vec!["NULL".to_string()]]
    );
}

#[test]
fn add_column_error_paths() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO t VALUES (1)");

    assert_eq!(
        state(&db, "ALTER TABLE t ADD COLUMN n BIGINT NOT NULL"),
        "23502"
    );
    assert_eq!(
        state(&db, "ALTER TABLE t ADD COLUMN n BIGINT PRIMARY KEY"),
        "42P16"
    );
    assert_eq!(state(&db, "ALTER TABLE t ADD COLUMN id BIGINT"), "42701");

    // 表为空时允许追加 NOT NULL 列。
    exec(&db, "CREATE TABLE empty_t (id BIGINT PRIMARY KEY)");
    exec(&db, "ALTER TABLE empty_t ADD COLUMN n BIGINT NOT NULL");
    assert_eq!(state(&db, "INSERT INTO empty_t (id) VALUES (1)"), "23502");
}

#[test]
fn drop_column_requires_cascade_for_dependents() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, age BIGINT, note TEXT)",
    );
    exec(&db, "CREATE INDEX t_age_idx ON t (age)");
    exec(&db, "INSERT INTO t VALUES (1, 5, 'x')");

    assert_eq!(state(&db, "ALTER TABLE t DROP COLUMN age"), "2BP01");

    exec(&db, "ALTER TABLE t DROP COLUMN age CASCADE");

    assert_eq!(
        format(&exec(&db, "SELECT id, note FROM t")),
        vec![vec!["1".to_string(), "x".to_string()]]
    );
    assert_eq!(state(&db, "SELECT age FROM t"), "42703");
    let indexes = exec(
        &db,
        "SELECT relname FROM pg_catalog.pg_class WHERE relname = 't_age_idx'",
    );
    assert!(indexes.rows.is_empty());
}

#[test]
fn drop_column_error_paths() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, note TEXT)");
    assert_eq!(state(&db, "ALTER TABLE t DROP COLUMN missing"), "42703");
    // 主键列不可删除。
    assert_eq!(state(&db, "ALTER TABLE t DROP COLUMN id"), "2BP01");
    // 唯一剩余列不可删除。
    exec(&db, "CREATE TABLE one_col (id BIGINT PRIMARY KEY)");
    assert_eq!(
        state(&db, "ALTER TABLE one_col DROP COLUMN id CASCADE"),
        "2BP01"
    );
    assert_eq!(count(&db, "one_col"), 0);
}

#[test]
fn drop_column_cascades_check_constraint() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, age BIGINT, note TEXT, CHECK (age >= 0))",
    );
    exec(&db, "INSERT INTO t VALUES (1, 5, 'x')");
    exec(&db, "ALTER TABLE t DROP COLUMN age CASCADE");
    // CHECK 已被一起删除，插入含任意 note 都成功。
    exec(&db, "INSERT INTO t VALUES (2, 'y')");
    assert_eq!(count(&db, "t"), 2);
}

// ---------------------------------------------------------------------------
// 列属性与约束
// ---------------------------------------------------------------------------

#[test]
fn set_default_only_affects_new_rows() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, n BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, 1)");

    exec(&db, "ALTER TABLE t ALTER COLUMN n SET DEFAULT 7");
    exec(&db, "INSERT INTO t (id) VALUES (2)");

    assert_eq!(
        format(&exec(&db, "SELECT id, n FROM t ORDER BY id")),
        vec![
            vec!["1".to_string(), "1".to_string()],
            vec!["2".to_string(), "7".to_string()],
        ]
    );

    exec(&db, "ALTER TABLE t ALTER COLUMN n DROP DEFAULT");
    exec(&db, "INSERT INTO t (id) VALUES (3)");
    assert_eq!(
        format(&exec(&db, "SELECT n FROM t WHERE id = 3")),
        vec![vec!["NULL".to_string()]]
    );
}

#[test]
fn set_not_null_validates_existing_rows() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, n BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, NULL)");

    assert_eq!(
        state(&db, "ALTER TABLE t ALTER COLUMN n SET NOT NULL"),
        "23502"
    );
    // 约束未被修改：NULL 仍可插入。
    exec(&db, "INSERT INTO t VALUES (2, NULL)");

    exec(&db, "UPDATE t SET n = 0 WHERE n IS NULL");
    exec(&db, "ALTER TABLE t ALTER COLUMN n SET NOT NULL");
    assert_eq!(state(&db, "INSERT INTO t VALUES (3, NULL)"), "23502");

    exec(&db, "ALTER TABLE t ALTER COLUMN n DROP NOT NULL");
    exec(&db, "INSERT INTO t VALUES (4, NULL)");
}

#[test]
fn add_unique_and_check_constraints() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, n BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, 1), (2, 2)");

    exec(&db, "ALTER TABLE t ADD CONSTRAINT t_n_key UNIQUE (n)");
    assert_eq!(state(&db, "INSERT INTO t VALUES (3, 1)"), "23505");

    exec(&db, "ALTER TABLE t ADD CONSTRAINT t_n_check CHECK (n > 0)");
    assert_eq!(state(&db, "INSERT INTO t VALUES (4, -1)"), "23514");

    // 重复添加同名约束。
    assert_eq!(
        state(&db, "ALTER TABLE t ADD CONSTRAINT t_n_key UNIQUE (n)"),
        "42710"
    );

    exec(&db, "ALTER TABLE t DROP CONSTRAINT t_n_check");
    exec(&db, "INSERT INTO t VALUES (5, -1)");
    // IF EXISTS 幂等。
    exec(&db, "ALTER TABLE t DROP CONSTRAINT IF EXISTS t_n_check");
    assert_eq!(
        state(&db, "ALTER TABLE t DROP CONSTRAINT t_n_check"),
        "42704"
    );
    // 主键约束可删除：行重新分配 rowid。
    exec(&db, "ALTER TABLE t DROP CONSTRAINT t_pkey");
    exec(&db, "INSERT INTO t VALUES (1, 3)");
}

#[test]
fn add_unique_constraint_rejects_duplicates_in_existing_rows() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, n BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, 1), (2, 1)");
    assert_eq!(
        state(&db, "ALTER TABLE t ADD CONSTRAINT t_n_key UNIQUE (n)"),
        "23505"
    );
    // 约束未创建，重复值仍可插入。
    exec(&db, "INSERT INTO t VALUES (3, 1)");
}

#[test]
fn add_check_constraint_rejects_existing_violations() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, n BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, -5)");
    assert_eq!(
        state(&db, "ALTER TABLE t ADD CONSTRAINT t_n_check CHECK (n > 0)"),
        "23514"
    );
}

// ---------------------------------------------------------------------------
// 原子性与可解释性
// ---------------------------------------------------------------------------

#[test]
fn alter_table_rolls_back() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO t VALUES (1)");

    let mut session = db.connect();
    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("ALTER TABLE t ADD COLUMN c BIGINT DEFAULT 0", &[])
        .unwrap();
    session.execute("ROLLBACK", &[]).unwrap();

    assert_eq!(state(&db, "SELECT c FROM t"), "42703");
    assert_eq!(count(&db, "t"), 1);
}

#[test]
fn alter_table_is_explainable() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    let plan = exec(&db, "EXPLAIN ALTER TABLE t ADD COLUMN c BIGINT");
    assert_eq!(format(&plan), vec![vec!["AlterTable t".to_string()]]);
    let plan = exec(&db, "EXPLAIN TRUNCATE t");
    assert_eq!(format(&plan), vec![vec!["Truncate t".to_string()]]);
}

#[test]
fn alter_table_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, n BIGINT)");
        exec(&db, "INSERT INTO t VALUES (1, 1)");
        exec(&db, "ALTER TABLE t ADD COLUMN c TEXT DEFAULT 'x'");
        exec(&db, "ALTER TABLE t RENAME COLUMN n TO num");
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(
        format(&exec(&db, "SELECT id, num, c FROM t")),
        vec![vec!["1".to_string(), "1".to_string(), "x".to_string()]]
    );
}
