//! M5d：行级安全（RLS）。

use dayudb::{Database, QueryResult};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    (dir, db)
}

fn exec_db(db: &Database, sql: &str) -> QueryResult {
    db.connect()
        .execute(sql, &[])
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

fn exec(db: &Database, user: &str, sql: &str) -> QueryResult {
    db.connect_as(user)
        .execute(sql, &[])
        .unwrap_or_else(|error| panic!("{user}: {sql}: {error}"))
}

fn format(result: &QueryResult) -> Vec<Vec<String>> {
    result
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn state(db: &Database, user: &str, sql: &str) -> String {
    match db.connect_as(user).execute(sql, &[]) {
        Ok(result) => panic!("{user}: {sql} unexpectedly succeeded: {:?}", result.rows),
        Err(error) => error.sqlstate().to_string(),
    }
}

/// 建好 `tenant` 表：id、tenant_id、name，含两行数据。
fn setup(db: &Database) {
    exec_db(db, "CREATE ROLE alice LOGIN");
    exec_db(db, "CREATE ROLE bob LOGIN");
    exec_db(
        db,
        "CREATE TABLE tenant (id BIGINT PRIMARY KEY, tenant_id BIGINT, name TEXT)",
    );
    exec_db(
        db,
        "INSERT INTO tenant VALUES (1, 1, 'a'), (2, 1, 'b'), (3, 2, 'c')",
    );
    exec_db(
        db,
        "GRANT SELECT, INSERT, UPDATE, DELETE ON tenant TO alice, bob",
    );
}

// ---------------------------------------------------------------------------
// 开关与默认拒绝
// ---------------------------------------------------------------------------

#[test]
fn enabling_rls_without_policy_denies_everything() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    assert!(exec(&db, "alice", "SELECT * FROM tenant").rows.is_empty());
    // 属主（dayudb）默认绕过。
    assert_eq!(exec_db(&db, "SELECT * FROM tenant").rows.len(), 3);
    // 超级用户始终绕过。
    assert_eq!(exec(&db, "dayudb", "SELECT * FROM tenant").rows.len(), 3);
}

#[test]
fn owner_is_subject_to_force_row_security() {
    let (_dir, db) = open();
    setup(&db);
    // 用非超级用户做属主，才能观察 FORCE 的效果。
    exec(
        &db,
        "alice",
        "CREATE TABLE owned (id BIGINT PRIMARY KEY, tenant_id BIGINT)",
    );
    exec(&db, "alice", "INSERT INTO owned VALUES (1, 1), (2, 2)");
    exec(
        &db,
        "alice",
        "CREATE POLICY owned_policy ON owned USING (tenant_id = 1)",
    );
    // 未 FORCE：属主绕过策略。
    exec(&db, "alice", "ALTER TABLE owned ENABLE ROW LEVEL SECURITY");
    assert_eq!(exec(&db, "alice", "SELECT * FROM owned").rows.len(), 2);
    // FORCE：属主也受策略约束。
    exec(&db, "alice", "ALTER TABLE owned FORCE ROW LEVEL SECURITY");
    assert_eq!(exec(&db, "alice", "SELECT * FROM owned").rows.len(), 1);
    exec(
        &db,
        "alice",
        "ALTER TABLE owned NO FORCE ROW LEVEL SECURITY",
    );
    assert_eq!(exec(&db, "alice", "SELECT * FROM owned").rows.len(), 2);
    // 超级用户始终绕过。
    assert_eq!(exec_db(&db, "SELECT * FROM owned").rows.len(), 2);
}

#[test]
fn disabling_rls_restores_full_visibility() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");
    assert!(exec(&db, "alice", "SELECT * FROM tenant").rows.is_empty());
    exec_db(&db, "ALTER TABLE tenant DISABLE ROW LEVEL SECURITY");
    assert_eq!(exec(&db, "alice", "SELECT * FROM tenant").rows.len(), 3);
}

// ---------------------------------------------------------------------------
// 策略语义
// ---------------------------------------------------------------------------

#[test]
fn using_policy_filters_rows() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY tenant_one ON tenant USING (tenant_id = 1)",
    );
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    assert_eq!(
        format(&exec(&db, "alice", "SELECT name FROM tenant ORDER BY id")),
        vec![vec!["a".to_string()], vec!["b".to_string()]]
    );
}

#[test]
fn permissive_policies_are_ored() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY p1 ON tenant FOR SELECT USING (tenant_id = 1)",
    );
    exec_db(
        &db,
        "CREATE POLICY p2 ON tenant FOR SELECT USING (tenant_id = 2)",
    );
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    assert_eq!(exec(&db, "alice", "SELECT * FROM tenant").rows.len(), 3);
}

#[test]
fn restrictive_policies_are_anded() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY p1 ON tenant FOR SELECT USING (tenant_id = 1)",
    );
    exec_db(
        &db,
        "CREATE POLICY p2 ON tenant AS RESTRICTIVE FOR SELECT USING (id = 1)",
    );
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    assert_eq!(
        format(&exec(&db, "alice", "SELECT id FROM tenant")),
        vec![vec!["1".to_string()]]
    );
}

#[test]
fn policy_roles_limit_applicability() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY alice_only ON tenant TO alice USING (tenant_id = 1)",
    );
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    assert_eq!(exec(&db, "alice", "SELECT * FROM tenant").rows.len(), 2);
    // bob 没有可用策略 → 0 行。
    assert!(exec(&db, "bob", "SELECT * FROM tenant").rows.is_empty());
}

#[test]
fn for_all_policy_covers_every_command() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY all_ops ON tenant FOR ALL USING (tenant_id = 1) WITH CHECK (tenant_id = 1)",
    );
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    exec(&db, "alice", "INSERT INTO tenant VALUES (10, 1, 'x')");
    assert_eq!(
        state(&db, "alice", "INSERT INTO tenant VALUES (11, 2, 'y')"),
        "42501"
    );
    exec(&db, "alice", "UPDATE tenant SET name = 'z' WHERE id = 1");
    // 租户 2 的行对 alice 不可见，因此 UPDATE 命中 0 行（不是报错）。
    let hidden = exec(&db, "alice", "UPDATE tenant SET name = 'q' WHERE id = 3");
    assert_eq!(hidden.affected, 0);
    exec(&db, "alice", "DELETE FROM tenant WHERE id = 2");
    // 租户 2 的行对 alice 不可见，所以删不掉。
    exec(&db, "alice", "DELETE FROM tenant WHERE id = 3");
}

// ---------------------------------------------------------------------------
// DML 校验
// ---------------------------------------------------------------------------

#[test]
fn insert_check_policy_blocks_rows() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY write_tenant_one ON tenant FOR INSERT WITH CHECK (tenant_id = 1)",
    );
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    exec(&db, "alice", "INSERT INTO tenant VALUES (10, 1, 'ok')");
    assert_eq!(
        state(&db, "alice", "INSERT INTO tenant VALUES (11, 2, 'bad')"),
        "42501"
    );
}

#[test]
fn update_uses_using_for_rows_and_check_for_new_values() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY upd ON tenant FOR UPDATE USING (tenant_id = 1) WITH CHECK (tenant_id = 1)",
    );
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    exec(&db, "alice", "UPDATE tenant SET name = 'x'");
    // 只剩 tenant_id = 1 的两行被改。
    assert_eq!(
        format(&exec_db(&db, "SELECT name FROM tenant ORDER BY id")),
        vec![
            vec!["x".to_string()],
            vec!["x".to_string()],
            vec!["c".to_string()],
        ]
    );
    assert_eq!(
        state(&db, "alice", "UPDATE tenant SET tenant_id = 2 WHERE id = 1"),
        "42501"
    );
}

#[test]
fn delete_uses_using_policy() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY del ON tenant FOR DELETE USING (tenant_id = 2)",
    );
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");

    exec(&db, "alice", "DELETE FROM tenant");
    assert_eq!(
        format(&exec_db(&db, "SELECT id FROM tenant ORDER BY id")),
        vec![vec!["1".to_string()], vec!["2".to_string()]]
    );
}

#[test]
fn policy_without_using_allows_every_row() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(&db, "CREATE POLICY open_policy ON tenant");
    exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");
    // 没有 USING 表达式等价于恒真。
    assert_eq!(exec(&db, "alice", "SELECT * FROM tenant").rows.len(), 3);

    exec_db(&db, "DROP POLICY open_policy ON tenant");
    exec_db(&db, "CREATE POLICY closed_policy ON tenant USING (false)");
    assert!(exec(&db, "alice", "SELECT * FROM tenant").rows.is_empty());
}

// ---------------------------------------------------------------------------
// 管理语句与元数据
// ---------------------------------------------------------------------------

#[test]
fn policy_management_rules() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(&db, "CREATE POLICY p ON tenant USING (tenant_id = 1)");
    assert_eq!(
        state(
            &db,
            "dayudb",
            "CREATE POLICY p ON tenant USING (tenant_id = 2)"
        ),
        "42710"
    );
    assert_eq!(state(&db, "alice", "CREATE POLICY q ON tenant"), "42501");
    assert_eq!(
        state(
            &db,
            "dayudb",
            "CREATE POLICY r ON tenant TO missing USING (id = 1)"
        ),
        "42704"
    );
    assert_eq!(
        state(&db, "dayudb", "DROP POLICY missing ON tenant"),
        "42704"
    );
    exec_db(&db, "DROP POLICY IF EXISTS missing ON tenant");
    exec_db(&db, "DROP POLICY p ON tenant");
    let remaining = exec_db(&db, "SELECT polname FROM pg_catalog.pg_policy");
    assert!(remaining.rows.is_empty());
}

#[test]
fn metadata_reports_policies_and_flags() {
    let (_dir, db) = open();
    setup(&db);
    exec_db(
        &db,
        "CREATE POLICY tenant_one ON tenant AS RESTRICTIVE FOR SELECT TO alice USING (tenant_id = 1)",
    );
    exec_db(&db, "ALTER TABLE tenant FORCE ROW LEVEL SECURITY");

    let policy = exec_db(
        &db,
        "SELECT polname, polcmd, polpermissive, polqual FROM pg_catalog.pg_policy",
    );
    assert_eq!(
        format(&policy),
        vec![vec![
            "tenant_one".to_string(),
            "r".to_string(),
            "f".to_string(),
            "tenant_id = 1".to_string(),
        ]]
    );

    let flags = exec_db(
        &db,
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_catalog.pg_class WHERE relname = 'tenant'",
    );
    assert_eq!(format(&flags), vec![vec!["t".to_string(), "t".to_string()]]);

    let view = exec_db(
        &db,
        "SELECT tablename, policyname, permissive, cmd FROM pg_policies",
    );
    assert_eq!(
        format(&view),
        vec![vec![
            "tenant".to_string(),
            "tenant_one".to_string(),
            "RESTRICTIVE".to_string(),
            "SELECT".to_string(),
        ]]
    );
}

#[test]
fn policies_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        setup(&db);
        exec_db(
            &db,
            "CREATE POLICY tenant_one ON tenant USING (tenant_id = 1)",
        );
        exec_db(&db, "ALTER TABLE tenant ENABLE ROW LEVEL SECURITY");
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(exec(&db, "alice", "SELECT * FROM tenant").rows.len(), 2);
}
