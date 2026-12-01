//! M5c：角色、属主与表级权限。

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

fn setup_roles(db: &Database) {
    exec_db(db, "CREATE ROLE alice LOGIN");
    exec_db(db, "CREATE ROLE bob LOGIN");
}

// ---------------------------------------------------------------------------
// 角色
// ---------------------------------------------------------------------------

#[test]
fn roles_are_created_and_listed() {
    let (_dir, db) = open();
    setup_roles(&db);
    let roles = exec(
        &db,
        "dayudb",
        "SELECT rolname, CASE WHEN rolcanlogin THEN 'yes' ELSE 'no' END, CASE WHEN rolsuper THEN 'yes' ELSE 'no' END FROM pg_roles ORDER BY rolname",
    );
    assert_eq!(
        format(&roles),
        vec![
            vec!["alice".to_string(), "yes".to_string(), "no".to_string()],
            vec!["bob".to_string(), "yes".to_string(), "no".to_string()],
            vec!["dayudb".to_string(), "yes".to_string(), "yes".to_string()],
        ]
    );
}

#[test]
fn duplicate_role_is_rejected() {
    let (_dir, db) = open();
    setup_roles(&db);
    assert_eq!(state(&db, "dayudb", "CREATE ROLE alice"), "42710");
}

#[test]
fn drop_role_rules() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec_db(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "dayudb", "ALTER TABLE t OWNER TO alice");

    assert_eq!(state(&db, "dayudb", "DROP ROLE alice"), "2BP01");
    assert_eq!(state(&db, "dayudb", "DROP ROLE dayudb"), "42501");
    exec(&db, "dayudb", "ALTER TABLE t OWNER TO dayudb");
    exec(&db, "dayudb", "DROP ROLE alice");
    // IF EXISTS 幂等，缺失时报 42704。
    exec_db(&db, "DROP ROLE IF EXISTS alice");
    assert_eq!(state(&db, "dayudb", "DROP ROLE alice"), "42704");
}

#[test]
fn only_superuser_manages_roles() {
    let (_dir, db) = open();
    setup_roles(&db);
    assert_eq!(state(&db, "alice", "CREATE ROLE carol"), "42501");
    assert_eq!(state(&db, "alice", "DROP ROLE bob"), "42501");
}

// ---------------------------------------------------------------------------
// 属主与权限
// ---------------------------------------------------------------------------

#[test]
fn owner_has_implicit_privileges() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(
        &db,
        "alice",
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)",
    );
    exec(&db, "alice", "INSERT INTO t VALUES (1, 'a')");
    exec(&db, "alice", "UPDATE t SET name = 'b'");
    exec(&db, "alice", "CREATE INDEX t_name_idx ON t (name)");
    exec(&db, "alice", "SELECT * FROM t");

    let owner = exec(
        &db,
        "dayudb",
        "SELECT tableowner FROM pg_tables WHERE tablename = 't'",
    );
    assert_eq!(format(&owner), vec![vec!["alice".to_string()]]);
}

#[test]
fn other_user_needs_grant() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(&db, "alice", "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "alice", "INSERT INTO t VALUES (1)");

    assert_eq!(state(&db, "bob", "SELECT * FROM t"), "42501");
    exec(&db, "alice", "GRANT SELECT ON t TO bob");
    assert_eq!(exec(&db, "bob", "SELECT * FROM t").rows.len(), 1);
    assert_eq!(state(&db, "bob", "INSERT INTO t VALUES (2)"), "42501");
    assert_eq!(state(&db, "bob", "UPDATE t SET id = 3"), "42501");
    assert_eq!(state(&db, "bob", "DELETE FROM t"), "42501");
    assert_eq!(state(&db, "bob", "TRUNCATE t"), "42501");

    exec(
        &db,
        "alice",
        "GRANT INSERT, UPDATE, DELETE, TRUNCATE ON t TO bob",
    );
    exec(&db, "bob", "INSERT INTO t VALUES (2)");
    exec(&db, "bob", "UPDATE t SET id = 3 WHERE id = 2");
    exec(&db, "bob", "TRUNCATE t");
}

#[test]
fn revoke_takes_effect_immediately() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(&db, "alice", "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "alice", "GRANT SELECT, INSERT ON t TO bob");
    exec(&db, "bob", "INSERT INTO t VALUES (1)");

    exec(&db, "alice", "REVOKE INSERT ON t FROM bob");
    assert_eq!(state(&db, "bob", "INSERT INTO t VALUES (2)"), "42501");
    exec(&db, "alice", "REVOKE SELECT ON t FROM bob");
    assert_eq!(state(&db, "bob", "SELECT * FROM t"), "42501");

    // 授权幂等：重复授予不报错。
    exec(&db, "alice", "GRANT SELECT ON t TO bob");
    exec(&db, "alice", "GRANT SELECT ON t TO bob");
}

#[test]
fn ddl_requires_ownership() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(
        &db,
        "alice",
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)",
    );
    exec(&db, "alice", "GRANT ALL ON t TO bob");

    assert_eq!(
        state(&db, "bob", "ALTER TABLE t ADD COLUMN n BIGINT"),
        "42501"
    );
    assert_eq!(
        state(&db, "bob", "CREATE INDEX t_name ON t (name)"),
        "42501"
    );
    assert_eq!(state(&db, "bob", "DROP TABLE t"), "42501");
    assert_eq!(state(&db, "bob", "GRANT SELECT ON t TO alice"), "42501");
}

#[test]
fn grant_all_covers_every_privilege() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(&db, "alice", "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "alice", "GRANT ALL ON t TO bob");
    exec(&db, "bob", "INSERT INTO t VALUES (1)");
    exec(&db, "bob", "SELECT * FROM t");
    exec(&db, "bob", "TRUNCATE t");
}

#[test]
fn foreign_key_requires_references_privilege() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(&db, "alice", "CREATE TABLE parent (id BIGINT PRIMARY KEY)");
    exec(
        &db,
        "bob",
        "CREATE TABLE child (id BIGINT PRIMARY KEY, pid BIGINT)",
    );

    assert_eq!(
        state(
            &db,
            "bob",
            "ALTER TABLE child ADD CONSTRAINT child_fk FOREIGN KEY (pid) REFERENCES parent (id)"
        ),
        "42501"
    );
    exec(&db, "alice", "GRANT REFERENCES ON parent TO bob");
    exec(
        &db,
        "bob",
        "ALTER TABLE child ADD CONSTRAINT child_fk FOREIGN KEY (pid) REFERENCES parent (id)",
    );
}

#[test]
fn owner_transfer_changes_ddl_rights() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(&db, "alice", "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "dayudb", "ALTER TABLE t OWNER TO bob");

    assert_eq!(
        state(&db, "alice", "ALTER TABLE t ADD COLUMN n BIGINT"),
        "42501"
    );
    exec(&db, "bob", "ALTER TABLE t ADD COLUMN n BIGINT");
    assert_eq!(
        state(&db, "dayudb", "ALTER TABLE t OWNER TO missing"),
        "42704"
    );
}

#[test]
fn drop_table_clears_grants() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(&db, "alice", "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "alice", "GRANT SELECT ON t TO bob");
    exec(&db, "alice", "DROP TABLE t");
    exec(&db, "alice", "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    assert_eq!(state(&db, "bob", "SELECT * FROM t"), "42501");
}

#[test]
fn unsupported_grant_forms_are_rejected() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(
        &db,
        "alice",
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)",
    );
    assert_eq!(
        state(&db, "alice", "GRANT SELECT (name) ON t TO bob"),
        "0A000"
    );
    assert_eq!(
        state(&db, "alice", "GRANT SELECT ON t TO bob WITH GRANT OPTION"),
        "0A000"
    );
    assert_eq!(state(&db, "alice", "GRANT SELECT ON t TO carol"), "42704");
    // 缺少 ON 的写法是语法错误；`ON ALL TABLES IN SCHEMA` 在单 schema 下接受。
    assert_eq!(
        state(&db, "alice", "GRANT ALL TABLES IN SCHEMA main TO bob"),
        "42601"
    );
    exec(
        &db,
        "alice",
        "GRANT SELECT ON ALL TABLES IN SCHEMA main TO bob",
    );
}

// ---------------------------------------------------------------------------
// 身份与元数据
// ---------------------------------------------------------------------------

#[test]
fn session_identity_is_visible() {
    let (_dir, db) = open();
    setup_roles(&db);
    let row = exec(&db, "bob", "SELECT current_user(), session_user()");
    assert_eq!(
        format(&row),
        vec![vec!["bob".to_string(), "bob".to_string()]]
    );
    let default_user = exec_db(&db, "SELECT current_user()");
    assert_eq!(format(&default_user), vec![vec!["dayudb".to_string()]]);
}

#[test]
fn metadata_reports_owner_and_privileges() {
    let (_dir, db) = open();
    setup_roles(&db);
    exec(&db, "alice", "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "alice", "GRANT SELECT, INSERT ON t TO bob");

    let privileges = exec(
        &db,
        "dayudb",
        "SELECT grantor, grantee, privilege_type FROM information_schema.table_privileges WHERE table_name = 't' ORDER BY privilege_type",
    );
    assert_eq!(
        format(&privileges),
        vec![
            vec!["alice".to_string(), "bob".to_string(), "INSERT".to_string()],
            vec!["alice".to_string(), "bob".to_string(), "SELECT".to_string()],
        ]
    );

    let owner = exec(
        &db,
        "dayudb",
        "SELECT pg_get_userbyid(relowner) FROM pg_class WHERE relname = 't'",
    );
    assert_eq!(format(&owner), vec![vec!["alice".to_string()]]);
}

#[test]
fn privileges_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        setup_roles(&db);
        exec(&db, "alice", "CREATE TABLE t (id BIGINT PRIMARY KEY)");
        exec(&db, "alice", "INSERT INTO t VALUES (1)");
        exec(&db, "alice", "GRANT SELECT ON t TO bob");
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(exec(&db, "bob", "SELECT * FROM t").rows.len(), 1);
    assert_eq!(state(&db, "bob", "INSERT INTO t VALUES (2)"), "42501");
}
