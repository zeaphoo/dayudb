//! 深层嵌套不能压垮进程：SQL 表达式与 JSON 都要有深度上限（54001）。

use dayudb::{AuditMode, Database, Durability, Options};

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

#[test]
fn deeply_nested_parentheses_error_instead_of_crashing() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let sql = format!("SELECT {}1{}", "(".repeat(2000), ")".repeat(2000));
    let error = session.execute(&sql, &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "54001");
    // 服务器仍然可用。
    assert_eq!(
        session.execute("SELECT 1", &[]).unwrap().rows[0][0].format(),
        "1"
    );
}

#[test]
fn deeply_nested_json_error_instead_of_crashing() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let json = format!("{}0{}", "[".repeat(2000), "]".repeat(2000));
    let error = session
        .execute(&format!("SELECT '{json}'::jsonb"), &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "54001");
    assert_eq!(
        session.execute("SELECT 1", &[]).unwrap().rows[0][0].format(),
        "1"
    );
}

#[test]
fn moderately_nested_json_still_works() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let json = format!("{}0{}", "[".repeat(100), "]".repeat(100));
    let result = session
        .execute(&format!("SELECT '{json}'::jsonb"), &[])
        .unwrap();
    assert!(result.rows[0][0].format().starts_with("[[["));
}

#[test]
fn recursive_sql_function_hits_depth_limit() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE FUNCTION infinite_recurse() RETURNS BIGINT AS 'SELECT infinite_recurse()' LANGUAGE sql",
            &[],
        )
        .unwrap();
    let error = session
        .execute("SELECT infinite_recurse()", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "54001");
    // 进程还在，服务器可继续服务。
    assert_eq!(
        session.execute("SELECT 1", &[]).unwrap().rows[0][0].format(),
        "1"
    );
}
