//! 递归 CTE（`WITH RECURSIVE ... UNION [ALL]`）。
//!
//! 语义与限制见 `openspec/changes/2026-12-05-recursive-cte/design.md`。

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

fn column(session: &mut Session, sql: &str, index: usize) -> Vec<String> {
    rows(session, sql)
        .into_iter()
        .map(|row| row[index].clone())
        .collect()
}

fn error_code(session: &mut Session, sql: &str) -> String {
    session
        .execute(sql, &[])
        .err()
        .map(|error| error.sqlstate().to_string())
        .unwrap_or_default()
}

fn setup_tree() -> (tempfile::TempDir, Database, Session) {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE tree (id BIGINT PRIMARY KEY, parent BIGINT, name TEXT)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "INSERT INTO tree VALUES (1,NULL,'root'),(2,1,'a'),(3,1,'b'),(4,2,'a1'),(5,2,'a2')",
            &[],
        )
        .unwrap();
    (dir, database, session)
}

#[test]
fn recursive_sequence_with_union_all() {
    let (_dir, _database, mut session) = setup_tree();
    assert_eq!(
        column(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 5) SELECT x FROM n",
            0
        ),
        ["1", "2", "3", "4", "5"]
    );
    // 递归项可以用聚合/表达式（每轮看到上一轮增量）。
    assert_eq!(
        rows(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x * 2 FROM n WHERE x < 20) SELECT max(x) FROM n"
        ),
        vec![vec!["32"]]
    );
}

#[test]
fn recursive_union_dedupes_across_iterations() {
    let (_dir, _database, mut session) = setup_tree();
    // UNION：常量递归项在第一轮之后被跨迭代去重，立即收敛。
    assert_eq!(
        column(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION SELECT x FROM n) SELECT x FROM n",
            0
        ),
        ["1"]
    );
    assert_eq!(
        column(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION SELECT (x + 1) % 3 FROM n) SELECT x FROM n ORDER BY x",
            0
        ),
        ["0", "1", "2"]
    );
}

#[test]
fn recursive_tree_traversal() {
    let (_dir, _database, mut session) = setup_tree();
    assert_eq!(
        rows(
            &mut session,
            "WITH RECURSIVE sub(id, name) AS ( \
                 SELECT id, name FROM tree WHERE id = 1 \
                 UNION ALL \
                 SELECT t.id, t.name FROM tree t JOIN sub s ON t.parent = s.id \
             ) SELECT id, name FROM sub ORDER BY id"
        ),
        vec![
            vec!["1", "root"],
            vec!["2", "a"],
            vec!["3", "b"],
            vec!["4", "a1"],
            vec!["5", "a2"],
        ]
    );
    // 向上遍历祖先链：递归项只引用一次（NULL 那一轮被 WHERE 截断）。
    assert_eq!(
        column(
            &mut session,
            "WITH RECURSIVE up(id) AS ( \
                 SELECT 4 UNION ALL \
                 SELECT t.parent FROM tree t, up u WHERE t.id = u.id AND u.id IS NOT NULL \
             ) SELECT id FROM up",
            0
        ),
        ["4", "2", "1", "NULL"]
    );
    // 同一递归项里引用 CTE 两次：PG 也不允许。
    assert_eq!(
        error_code(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT a.x + b.x FROM n a, n b WHERE a.x < 3) SELECT * FROM n"
        ),
        "0A000"
    );
}

#[test]
fn recursive_cte_can_be_referenced_multiple_times() {
    let (_dir, _database, mut session) = setup_tree();
    assert_eq!(
        rows(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 3) \
             SELECT (SELECT max(x) FROM n), (SELECT count(*) FROM n)"
        ),
        vec![vec!["3", "3"]]
    );
    // CTE 体上的 ORDER BY 在迭代结束后生效。
    assert_eq!(
        column(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 3 ORDER BY x DESC) SELECT x FROM n",
            0
        ),
        ["3", "2", "1"]
    );
}

#[test]
fn recursive_cte_limits_and_errors() {
    let (_dir, _database, mut session) = setup_tree();
    // 无限递归 → 54001（迭代上限）
    assert_eq!(
        error_code(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x FROM n) SELECT * FROM n"
        ),
        "54001"
    );
    // INTERSECT / EXCEPT
    for sql in [
        "WITH RECURSIVE n(x) AS (SELECT 1 INTERSECT SELECT x FROM n) SELECT * FROM n",
        "WITH RECURSIVE n(x) AS (SELECT 1 EXCEPT SELECT x FROM n) SELECT * FROM n",
    ] {
        assert_eq!(error_code(&mut session, sql), "0A000", "{sql}");
    }
    // CTE 体上的 LIMIT
    assert_eq!(
        error_code(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n LIMIT 3) SELECT * FROM n"
        ),
        "0A000"
    );
    // 列数不一致
    assert_eq!(
        error_code(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1, 2 FROM n WHERE x < 3) SELECT * FROM n"
        ),
        "42601"
    );
    // 别名数量不一致
    assert_eq!(
        error_code(
            &mut session,
            "WITH RECURSIVE n(x, y) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 3) SELECT * FROM n"
        ),
        "42601"
    );
    // 混合 UNION / UNION ALL
    assert_eq!(
        error_code(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION SELECT 2 UNION ALL SELECT x + 1 FROM n WHERE x < 3) SELECT * FROM n"
        ),
        "0A000"
    );
}

#[test]
fn with_recursive_without_self_reference_is_a_normal_cte() {
    let (_dir, _database, mut session) = setup_tree();
    assert_eq!(
        column(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1) SELECT x FROM n",
            0
        ),
        ["1"]
    );
    // 引用一个不存在的表仍然是 42P01，而不是静默空集。
    assert_eq!(
        error_code(
            &mut session,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x FROM missing) SELECT * FROM n"
        ),
        "42P01"
    );
}
