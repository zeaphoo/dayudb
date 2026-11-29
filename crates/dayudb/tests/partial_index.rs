//! 部分索引：谓词匹配才建条目，唯一约束只约束命中行。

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

fn value(session: &mut Session, sql: &str) -> String {
    session.execute(sql, &[]).unwrap().rows[0][0].format()
}

fn explain(session: &mut Session, sql: &str) -> String {
    session
        .execute(&format!("EXPLAIN {sql}"), &[])
        .unwrap()
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn partial_index_predicate_and_plan() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, active BOOLEAN, v BIGINT)",
            &[],
        )
        .unwrap();
    let values = (1..=400)
        .map(|id| format!("({id}, {}, {})", id % 2 == 0, id))
        .collect::<Vec<_>>()
        .join(",");
    session
        .execute(&format!("INSERT INTO t VALUES {values}"), &[])
        .unwrap();
    session
        .execute("CREATE INDEX p ON t (v) WHERE active", &[])
        .unwrap();

    assert_eq!(
        value(
            &mut session,
            "SELECT indpred FROM pg_index \
             WHERE indexrelid = (SELECT oid FROM pg_class WHERE relname = 'p')"
        ),
        "active"
    );

    let plan = explain(&mut session, "SELECT * FROM t WHERE active AND v = 10");
    assert!(plan.contains("IndexScan using p"), "plan: {plan}");
    let plan = explain(&mut session, "SELECT * FROM t WHERE v = 10");
    assert!(!plan.contains("IndexScan"), "plan: {plan}");
}

#[test]
fn partial_unique_index_only_constrains_matching_rows() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, active BOOLEAN, v BIGINT)",
            &[],
        )
        .unwrap();
    session
        .execute("CREATE UNIQUE INDEX u ON t (v) WHERE active", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, TRUE, 10)", &[])
        .unwrap();
    let error = session
        .execute("INSERT INTO t VALUES (2, TRUE, 10)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
    // 不命中谓词的行不受约束。
    session
        .execute("INSERT INTO t VALUES (3, FALSE, 10)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (4, FALSE, 10)", &[])
        .unwrap();

    // 跨谓词边界：active -> false 后释放唯一键。
    session
        .execute("UPDATE t SET active = FALSE WHERE id = 1", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (5, TRUE, 10)", &[])
        .unwrap();
    assert_eq!(
        value(&mut session, "SELECT count(*) FROM t WHERE v = 10"),
        "4"
    );
}

#[test]
fn partial_index_can_be_created_for_existing_rows() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, active BOOLEAN, v BIGINT)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "INSERT INTO t VALUES (1, TRUE, 10), (2, TRUE, 20), (3, FALSE, 30)",
            &[],
        )
        .unwrap();
    session
        .execute("CREATE UNIQUE INDEX u ON t (v) WHERE active", &[])
        .unwrap();
    let error = session
        .execute("INSERT INTO t VALUES (4, TRUE, 20)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
}
