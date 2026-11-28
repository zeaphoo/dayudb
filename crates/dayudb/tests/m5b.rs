//! M5b：外键与引用完整性。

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
    exec(db, &format!("SELECT COUNT(*) FROM {table}")).rows[0][0]
        .format()
        .parse()
        .unwrap()
}

fn parent_child(db: &Database, action: &str) {
    exec(db, "CREATE TABLE parent (id BIGINT PRIMARY KEY, name TEXT)");
    exec(
        db,
        &format!(
            "CREATE TABLE child (id BIGINT PRIMARY KEY, parent_id BIGINT REFERENCES parent(id) {action}, note TEXT)"
        ),
    );
}

// ---------------------------------------------------------------------------
// 定义与校验
// ---------------------------------------------------------------------------

#[test]
fn foreign_key_rejects_orphan_child_row() {
    let (_dir, db) = open();
    parent_child(&db, "");
    exec(&db, "INSERT INTO parent VALUES (1, 'a')");
    exec(&db, "INSERT INTO child VALUES (10, 1, 'ok')");
    assert_eq!(
        state(&db, "INSERT INTO child VALUES (11, 99, 'bad')"),
        "23503"
    );
    assert_eq!(count(&db, "child"), 1);
}

#[test]
fn null_foreign_key_is_allowed() {
    let (_dir, db) = open();
    parent_child(&db, "");
    exec(&db, "INSERT INTO child VALUES (1, NULL, 'x')");
    assert_eq!(count(&db, "child"), 1);
}

#[test]
fn update_child_checks_reference() {
    let (_dir, db) = open();
    parent_child(&db, "");
    exec(&db, "INSERT INTO parent VALUES (1, 'a')");
    exec(&db, "INSERT INTO child VALUES (10, 1, 'ok')");
    assert_eq!(state(&db, "UPDATE child SET parent_id = 5"), "23503");
    // 置空允许。
    exec(&db, "UPDATE child SET parent_id = NULL");
}

#[test]
fn references_non_unique_column_is_rejected() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE parent (id BIGINT PRIMARY KEY, name TEXT)",
    );
    assert_eq!(
        state(
            &db,
            "CREATE TABLE child (id BIGINT PRIMARY KEY, name TEXT REFERENCES parent(name))"
        ),
        "42830"
    );
    assert_eq!(
        state(
            &db,
            "CREATE TABLE child (id BIGINT PRIMARY KEY, rid BIGINT REFERENCES parent(id2))"
        ),
        "42703"
    );
    assert_eq!(
        state(
            &db,
            "CREATE TABLE child (id BIGINT PRIMARY KEY, name BIGINT REFERENCES parent(name))"
        ),
        "42804"
    );
    assert_eq!(
        state(
            &db,
            "CREATE TABLE child (id BIGINT PRIMARY KEY, pid BIGINT REFERENCES missing(id))"
        ),
        "42P01"
    );
}

#[test]
fn composite_and_table_level_foreign_keys() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE parent (a BIGINT, b BIGINT, PRIMARY KEY (a, b))",
    );
    exec(
        &db,
        "CREATE TABLE child (id BIGINT PRIMARY KEY, a BIGINT, b BIGINT,
         CONSTRAINT child_fk FOREIGN KEY (a, b) REFERENCES parent (a, b))",
    );
    exec(&db, "INSERT INTO parent VALUES (1, 2)");
    exec(&db, "INSERT INTO child VALUES (10, 1, 2)");
    assert_eq!(state(&db, "INSERT INTO child VALUES (11, 1, 3)"), "23503");
}

#[test]
fn self_referencing_foreign_key() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE node (id BIGINT PRIMARY KEY, parent_id BIGINT REFERENCES node(id) ON DELETE CASCADE)",
    );
    exec(&db, "INSERT INTO node VALUES (1, NULL)");
    exec(&db, "INSERT INTO node VALUES (2, 1)");
    exec(&db, "INSERT INTO node VALUES (3, 2)");
    assert_eq!(state(&db, "INSERT INTO node VALUES (4, 9)"), "23503");
    exec(&db, "DELETE FROM node WHERE id = 1");
    // 级联链：1 → 2 → 3。
    assert_eq!(count(&db, "node"), 0);
}

// ---------------------------------------------------------------------------
// 父表删除 / 更新的引用动作
// ---------------------------------------------------------------------------

#[test]
fn delete_blocked_by_default() {
    let (_dir, db) = open();
    parent_child(&db, "");
    exec(&db, "INSERT INTO parent VALUES (1, 'a')");
    exec(&db, "INSERT INTO child VALUES (10, 1, 'x')");
    assert_eq!(state(&db, "DELETE FROM parent WHERE id = 1"), "23503");
    assert_eq!(count(&db, "parent"), 1);
    assert_eq!(count(&db, "child"), 1);
}

#[test]
fn delete_restrict_is_blocking() {
    let (_dir, db) = open();
    parent_child(&db, "ON DELETE RESTRICT");
    exec(&db, "INSERT INTO parent VALUES (1, 'a')");
    exec(&db, "INSERT INTO child VALUES (10, 1, 'x')");
    assert_eq!(state(&db, "DELETE FROM parent WHERE id = 1"), "23503");
}

#[test]
fn delete_cascade_removes_children() {
    let (_dir, db) = open();
    parent_child(&db, "ON DELETE CASCADE");
    exec(&db, "CREATE INDEX child_parent_idx ON child (parent_id)");
    exec(&db, "INSERT INTO parent VALUES (1, 'a'), (2, 'b')");
    exec(
        &db,
        "INSERT INTO child VALUES (10, 1, 'x'), (11, 1, 'y'), (12, 2, 'z')",
    );

    exec(&db, "DELETE FROM parent WHERE id = 1");
    assert_eq!(count(&db, "parent"), 1);
    assert_eq!(count(&db, "child"), 1);

    // 索引条目同步清理：按旧值查询为空。
    let remaining = exec(&db, "SELECT id FROM child WHERE parent_id = 1");
    assert!(remaining.rows.is_empty());
    let kept = exec(&db, "SELECT id FROM child WHERE parent_id = 2");
    assert_eq!(format(&kept), vec![vec!["12".to_string()]]);
}

#[test]
fn delete_set_null_and_set_default() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE parent (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO parent VALUES (1), (7)");
    exec(
        &db,
        "CREATE TABLE child (id BIGINT PRIMARY KEY, parent_id BIGINT DEFAULT 7 REFERENCES parent(id) ON DELETE SET DEFAULT)",
    );
    exec(&db, "INSERT INTO child VALUES (10, 1)");
    exec(&db, "DELETE FROM parent WHERE id = 1");
    assert_eq!(
        format(&exec(&db, "SELECT parent_id FROM child")),
        vec![vec!["7".to_string()]]
    );

    // SET NULL
    exec(&db, "CREATE TABLE parent2 (id BIGINT PRIMARY KEY)");
    exec(
        &db,
        "CREATE TABLE child2 (id BIGINT PRIMARY KEY, parent_id BIGINT REFERENCES parent2(id) ON DELETE SET NULL)",
    );
    exec(&db, "INSERT INTO parent2 VALUES (1)");
    exec(&db, "INSERT INTO child2 VALUES (10, 1)");
    exec(&db, "DELETE FROM parent2 WHERE id = 1");
    assert_eq!(
        format(&exec(&db, "SELECT parent_id FROM child2")),
        vec![vec!["NULL".to_string()]]
    );
}

#[test]
fn set_null_on_not_null_column_fails() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE parent (id BIGINT PRIMARY KEY)");
    exec(
        &db,
        "CREATE TABLE child (id BIGINT PRIMARY KEY, parent_id BIGINT NOT NULL REFERENCES parent(id) ON DELETE SET NULL)",
    );
    exec(&db, "INSERT INTO parent VALUES (1)");
    exec(&db, "INSERT INTO child VALUES (10, 1)");
    assert_eq!(state(&db, "DELETE FROM parent WHERE id = 1"), "23502");
}

#[test]
fn update_parent_cascade_updates_children() {
    let (_dir, db) = open();
    parent_child(&db, "ON UPDATE CASCADE ON DELETE CASCADE");
    exec(&db, "INSERT INTO parent VALUES (1, 'a')");
    exec(&db, "INSERT INTO child VALUES (10, 1, 'x')");

    exec(&db, "UPDATE parent SET id = 5 WHERE id = 1");
    assert_eq!(
        format(&exec(&db, "SELECT parent_id FROM child")),
        vec![vec!["5".to_string()]]
    );
    assert_eq!(
        format(&exec(&db, "SELECT id FROM parent")),
        vec![vec!["5".to_string()]]
    );
}

#[test]
fn update_parent_blocked_without_cascade() {
    let (_dir, db) = open();
    parent_child(&db, "");
    exec(&db, "INSERT INTO parent VALUES (1, 'a')");
    exec(&db, "INSERT INTO child VALUES (10, 1, 'x')");
    assert_eq!(state(&db, "UPDATE parent SET id = 2 WHERE id = 1"), "23503");
    // 非被引用列可以自由更新。
    exec(&db, "UPDATE parent SET name = 'b' WHERE id = 1");
}

#[test]
fn cascade_chain_through_three_tables() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE a (id BIGINT PRIMARY KEY)");
    exec(
        &db,
        "CREATE TABLE b (id BIGINT PRIMARY KEY, a_id BIGINT REFERENCES a(id) ON DELETE CASCADE)",
    );
    exec(
        &db,
        "CREATE TABLE c (id BIGINT PRIMARY KEY, b_id BIGINT REFERENCES b(id) ON DELETE CASCADE)",
    );
    exec(&db, "INSERT INTO a VALUES (1)");
    exec(&db, "INSERT INTO b VALUES (10, 1)");
    exec(&db, "INSERT INTO c VALUES (100, 10)");
    exec(&db, "DELETE FROM a WHERE id = 1");
    assert_eq!(count(&db, "a"), 0);
    assert_eq!(count(&db, "b"), 0);
    assert_eq!(count(&db, "c"), 0);
}

// ---------------------------------------------------------------------------
// DDL
// ---------------------------------------------------------------------------

#[test]
fn alter_table_adds_foreign_key() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE parent (id BIGINT PRIMARY KEY)");
    exec(
        &db,
        "CREATE TABLE child (id BIGINT PRIMARY KEY, parent_id BIGINT)",
    );
    exec(&db, "INSERT INTO parent VALUES (1)");
    exec(&db, "INSERT INTO child VALUES (10, 1)");

    exec(
        &db,
        "ALTER TABLE child ADD CONSTRAINT child_parent_fkey FOREIGN KEY (parent_id) REFERENCES parent (id)",
    );
    assert_eq!(state(&db, "INSERT INTO child VALUES (11, 9)"), "23503");

    exec(&db, "ALTER TABLE child DROP CONSTRAINT child_parent_fkey");
    exec(&db, "INSERT INTO child VALUES (11, 9)");
    assert_eq!(count(&db, "child"), 2);
}

#[test]
fn alter_table_add_foreign_key_validates_existing_rows() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE parent (id BIGINT PRIMARY KEY)");
    exec(
        &db,
        "CREATE TABLE child (id BIGINT PRIMARY KEY, parent_id BIGINT)",
    );
    exec(&db, "INSERT INTO child VALUES (10, 9)");
    assert_eq!(
        state(
            &db,
            "ALTER TABLE child ADD CONSTRAINT child_parent_fkey FOREIGN KEY (parent_id) REFERENCES parent (id)"
        ),
        "23503"
    );
}

#[test]
fn drop_table_requires_cascade() {
    let (_dir, db) = open();
    parent_child(&db, "ON DELETE CASCADE");
    assert_eq!(state(&db, "DROP TABLE parent"), "2BP01");

    exec(&db, "DROP TABLE parent CASCADE");
    // 子表仍在，外键已被移除，可以插入任意 parent_id。
    exec(&db, "INSERT INTO child VALUES (10, 99, 'orphan')");
    assert_eq!(count(&db, "child"), 1);
    let constraints = exec(
        &db,
        "SELECT conname FROM pg_catalog.pg_constraint WHERE contype = 'f'",
    );
    assert!(constraints.rows.is_empty());
}

#[test]
fn truncate_referenced_table_is_rejected() {
    let (_dir, db) = open();
    parent_child(&db, "");
    assert_eq!(state(&db, "TRUNCATE parent"), "0A000");
    // 未被引用的子表可以清空。
    exec(&db, "TRUNCATE child");
}

#[test]
fn drop_column_with_foreign_key_dependency() {
    let (_dir, db) = open();
    parent_child(&db, "");
    assert_eq!(
        state(&db, "ALTER TABLE child DROP COLUMN parent_id"),
        "2BP01"
    );
    exec(&db, "ALTER TABLE child DROP COLUMN parent_id CASCADE");
    exec(&db, "INSERT INTO child VALUES (10, 'orphan')");
}

#[test]
fn drop_referenced_column_requires_cascade() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE parent (id BIGINT PRIMARY KEY, code TEXT)",
    );
    exec(
        &db,
        "ALTER TABLE parent ADD CONSTRAINT parent_code_key UNIQUE (code)",
    );
    exec(
        &db,
        "CREATE TABLE child (id BIGINT PRIMARY KEY, code TEXT REFERENCES parent(code))",
    );
    assert_eq!(state(&db, "ALTER TABLE parent DROP COLUMN code"), "2BP01");
    exec(&db, "ALTER TABLE parent DROP COLUMN code CASCADE");
    exec(&db, "INSERT INTO child VALUES (10, 'orphan')");
    assert_eq!(count(&db, "child"), 1);
}

#[test]
fn rename_table_keeps_foreign_key_working() {
    let (_dir, db) = open();
    parent_child(&db, "");
    exec(&db, "ALTER TABLE parent RENAME TO guardians");
    exec(&db, "INSERT INTO guardians VALUES (1, 'a')");
    exec(&db, "INSERT INTO child VALUES (10, 1, 'x')");
    assert_eq!(
        state(&db, "INSERT INTO child VALUES (11, 99, 'bad')"),
        "23503"
    );
}

#[test]
fn rename_referenced_column_keeps_foreign_key_working() {
    let (_dir, db) = open();
    parent_child(&db, "");
    exec(&db, "ALTER TABLE parent RENAME COLUMN id TO guardian_id");
    exec(&db, "INSERT INTO parent VALUES (1, 'a')");
    exec(&db, "INSERT INTO child VALUES (10, 1, 'x')");
    assert_eq!(
        state(&db, "INSERT INTO child VALUES (11, 99, 'bad')"),
        "23503"
    );
}

#[test]
fn dropping_unique_constraint_used_by_foreign_key_is_blocked() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE parent (id BIGINT PRIMARY KEY, code TEXT)",
    );
    exec(
        &db,
        "ALTER TABLE parent ADD CONSTRAINT parent_code_key UNIQUE (code)",
    );
    exec(
        &db,
        "CREATE TABLE child (id BIGINT PRIMARY KEY, code TEXT REFERENCES parent(code))",
    );
    assert_eq!(
        state(&db, "ALTER TABLE parent DROP CONSTRAINT parent_code_key"),
        "2BP01"
    );
    exec(
        &db,
        "ALTER TABLE parent DROP CONSTRAINT parent_code_key CASCADE",
    );
    exec(&db, "INSERT INTO child VALUES (1, 'orphan')");
}

// ---------------------------------------------------------------------------
// 元数据
// ---------------------------------------------------------------------------

#[test]
fn pg_constraint_exposes_foreign_keys() {
    let (_dir, db) = open();
    parent_child(&db, "ON DELETE CASCADE ON UPDATE RESTRICT");
    let rows = exec(
        &db,
        "SELECT conname, contype, confupdtype, confdeltype, confkey FROM pg_catalog.pg_constraint WHERE contype = 'f'",
    );
    assert_eq!(
        format(&rows),
        vec![vec![
            "child_parent_id_fkey".to_string(),
            "f".to_string(),
            "r".to_string(),
            "c".to_string(),
            "1".to_string(),
        ]]
    );
    let target = exec(
        &db,
        "SELECT confrelid FROM pg_catalog.pg_constraint WHERE conname = 'child_parent_id_fkey'",
    );
    let parent_oid = exec(
        &db,
        "SELECT oid FROM pg_catalog.pg_class WHERE relname = 'parent'",
    );
    assert_eq!(target.rows[0][0].format(), parent_oid.rows[0][0].format());
}

#[test]
fn information_schema_reports_foreign_keys() {
    let (_dir, db) = open();
    parent_child(&db, "ON DELETE CASCADE");

    let constraints = exec(
        &db,
        "SELECT constraint_name, constraint_type FROM information_schema.table_constraints WHERE constraint_type = 'FOREIGN KEY'",
    );
    assert_eq!(
        format(&constraints),
        vec![vec![
            "child_parent_id_fkey".to_string(),
            "FOREIGN KEY".to_string(),
        ]]
    );

    let key_usage = exec(
        &db,
        "SELECT column_name, position_in_unique_constraint FROM information_schema.key_column_usage WHERE constraint_name = 'child_parent_id_fkey'",
    );
    assert_eq!(
        format(&key_usage),
        vec![vec!["parent_id".to_string(), "1".to_string()]]
    );

    let referential = exec(
        &db,
        "SELECT constraint_name, unique_constraint_name, delete_rule, update_rule FROM information_schema.referential_constraints",
    );
    assert_eq!(
        format(&referential),
        vec![vec![
            "child_parent_id_fkey".to_string(),
            "parent_pkey".to_string(),
            "CASCADE".to_string(),
            "NO ACTION".to_string(),
        ]]
    );
}

#[test]
fn foreign_keys_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        parent_child(&db, "ON DELETE CASCADE");
        exec(&db, "INSERT INTO parent VALUES (1, 'a')");
        exec(&db, "INSERT INTO child VALUES (10, 1, 'x')");
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(
        state(&db, "INSERT INTO child VALUES (11, 99, 'bad')"),
        "23503"
    );
    exec(&db, "DELETE FROM parent WHERE id = 1");
    assert_eq!(count(&db, "child"), 0);
}
