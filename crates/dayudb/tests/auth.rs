//! 多用户认证：角色口令（SCRAM 校验子）、`pg_authid`/`pg_shadow`、`SET ROLE`、
//! schema 级 `GRANT CREATE` 与 `CREATE TYPE/DOMAIN` 的权限门禁。
//!
//! 设计见 `openspec/changes/2026-12-12-compat-remaining/design.md` §9。

use dayudb::{AuditMode, Database, Durability, Options, Session};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    (dir, database)
}

fn rows(session: &mut Session, sql: &str) -> Vec<Vec<String>> {
    session
        .query(sql, &[])
        .unwrap()
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn scalar(session: &mut Session, sql: &str) -> String {
    rows(session, sql)[0][0].clone()
}

fn code(session: &mut Session, sql: &str) -> String {
    session
        .execute(sql, &[])
        .err()
        .map(|error| error.sqlstate().to_string())
        .unwrap_or_default()
}

#[test]
fn role_password_is_stored_as_scram_verifier() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE ROLE alice LOGIN PASSWORD 'secret'", &[])
        .unwrap();
    session.execute("CREATE ROLE worker NOLOGIN", &[]).unwrap();

    let verifier = scalar(
        &mut session,
        "SELECT rolpassword FROM pg_authid WHERE rolname = 'alice'",
    );
    assert!(verifier.starts_with("SCRAM-SHA-256$4096:"), "{verifier}");
    // 明文口令不出现在目录里。
    assert!(!verifier.contains("secret"));
    // 解析回校验子后仍可用于验证（供备份/恢复）。
    let parsed = dayudb::parse_verifier(&verifier).expect("verifier parses");
    assert_eq!(parsed.iterations, 4096);
    assert_eq!(parsed.stored_key.len(), 32);

    assert_eq!(
        scalar(
            &mut session,
            "SELECT rolcanlogin FROM pg_authid WHERE rolname = 'worker'"
        ),
        "f"
    );
    assert_eq!(
        scalar(
            &mut session,
            "SELECT passwd FROM pg_shadow WHERE usename = 'alice'"
        ),
        verifier
    );

    // `ALTER ROLE ... PASSWORD NULL` 清除口令。
    session
        .execute("ALTER ROLE alice PASSWORD NULL", &[])
        .unwrap();
    assert_eq!(
        scalar(
            &mut session,
            "SELECT COALESCE(rolpassword, 'NULL') FROM pg_authid WHERE rolname = 'alice'"
        ),
        "NULL"
    );
    // 再设置新口令会生成不同的校验子（随机 salt）。
    session
        .execute("ALTER ROLE alice PASSWORD 'secret'", &[])
        .unwrap();
    let updated = scalar(
        &mut session,
        "SELECT rolpassword FROM pg_authid WHERE rolname = 'alice'",
    );
    assert!(updated.starts_with("SCRAM-SHA-256$"));
    assert_ne!(updated, verifier);
}

#[test]
fn set_role_changes_current_user_not_session_user() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("CREATE ROLE alice LOGIN", &[]).unwrap();

    assert_eq!(
        rows(&mut session, "SELECT session_user, current_user"),
        vec![vec!["dayudb", "dayudb"]]
    );
    session.execute("SET ROLE alice", &[]).unwrap();
    assert_eq!(
        rows(&mut session, "SELECT session_user, current_user"),
        vec![vec!["dayudb", "alice"]]
    );
    // `SET ROLE NONE` / `RESET ROLE` 回到登录用户。
    session.execute("SET ROLE NONE", &[]).unwrap();
    assert_eq!(scalar(&mut session, "SELECT current_user"), "dayudb");
    session.execute("SET ROLE alice", &[]).unwrap();
    session.execute("RESET ROLE", &[]).unwrap();
    assert_eq!(scalar(&mut session, "SELECT current_user"), "dayudb");
    assert_eq!(
        code(&mut session, "SET ROLE ghost"),
        "42704",
        "unknown role is rejected"
    );
}

#[test]
fn schema_create_privilege_gates_type_creation() {
    let (_dir, database) = open();
    let mut admin = database.connect();
    admin.execute("CREATE ROLE alice LOGIN", &[]).unwrap();
    admin.execute("CREATE ROLE bob LOGIN", &[]).unwrap();

    let mut alice = database.connect_as("alice");
    // 没有授权：不能建类型/域。
    assert_eq!(code(&mut alice, "CREATE TYPE mood AS ENUM ('a')"), "42501");
    assert_eq!(
        code(&mut alice, "CREATE DOMAIN pos AS BIGINT CHECK (VALUE > 0)"),
        "42501"
    );

    admin
        .execute("GRANT CREATE ON SCHEMA public TO alice", &[])
        .unwrap();
    alice
        .execute("CREATE TYPE mood AS ENUM ('sad', 'happy')", &[])
        .unwrap();
    alice
        .execute("CREATE DOMAIN pos AS BIGINT CHECK (VALUE > 0)", &[])
        .unwrap();

    // bob 仍被拒绝。
    let mut bob = database.connect_as("bob");
    assert_eq!(code(&mut bob, "CREATE TYPE other AS ENUM ('x')"), "42501");

    // 撤销后 alice 也不能再建。
    admin
        .execute("REVOKE CREATE ON SCHEMA public FROM alice", &[])
        .unwrap();
    assert_eq!(code(&mut alice, "CREATE TYPE mood2 AS ENUM ('x')"), "42501");
    // 已有类型仍然可用。
    alice
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, m mood)", &[])
        .unwrap();
    alice
        .execute("INSERT INTO t VALUES (1, 'happy')", &[])
        .unwrap();
    assert_eq!(scalar(&mut alice, "SELECT m FROM t"), "happy");

    // schema owner 无需额外授权即可建类型。
    admin.execute("CREATE ROLE carol LOGIN", &[]).unwrap();
    admin
        .execute("CREATE SCHEMA carol AUTHORIZATION carol", &[])
        .unwrap();
    let mut carol = database.connect_as("carol");
    carol
        .execute("CREATE TYPE carol.skill AS ENUM ('rust')", &[])
        .unwrap();
}

#[test]
fn grant_on_schema_requires_ownership() {
    let (_dir, database) = open();
    let mut admin = database.connect();
    admin.execute("CREATE ROLE alice LOGIN", &[]).unwrap();
    admin.execute("CREATE ROLE bob LOGIN", &[]).unwrap();
    admin
        .execute("CREATE SCHEMA bob AUTHORIZATION bob", &[])
        .unwrap();

    // bob 是 owner，可以授权；alice 不行。
    let mut bob = database.connect_as("bob");
    bob.execute("GRANT USAGE ON SCHEMA bob TO alice", &[])
        .unwrap();
    let mut alice = database.connect_as("alice");
    assert_eq!(
        code(&mut alice, "GRANT CREATE ON SCHEMA bob TO alice"),
        "42501"
    );
    // 不存在的 schema 报 3F000。
    assert_eq!(
        code(&mut bob, "GRANT USAGE ON SCHEMA missing TO alice"),
        "3F000"
    );
    // 不存在的角色报 42704。
    assert_eq!(
        code(&mut bob, "GRANT USAGE ON SCHEMA bob TO ghost"),
        "42704"
    );
}
