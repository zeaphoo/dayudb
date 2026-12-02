//! 冻结清单：这些构造必须明确报错，不能返回近似结果（docs/compatibility.md 8.8）。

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
fn frozen_constructs_error() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();

    let cases: &[(&str, &str)] = &[
        // 窗口：RANGE 偏移帧要求单个数值 ORDER BY 键
        (
            "SELECT sum(v) OVER (ORDER BY id, v RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) FROM t",
            "0A000",
        ),
        // 窗口套聚合（需先算聚合再算窗口）
        (
            "SELECT rank() OVER (ORDER BY sum(v)) FROM t GROUP BY id",
            "0A000",
        ),
        // 窗口函数出现在 WHERE：SQL 语义禁止
        ("SELECT id FROM t WHERE row_number() OVER () = 1", "42P20"),
        // 未支持的数组形态：多维、未支持的元素类型、数组排序比较
        (
            "CREATE TABLE arr (id BIGINT PRIMARY KEY, v INT[][])",
            "0A000",
        ),
        (
            "CREATE TABLE arr (id BIGINT PRIMARY KEY, v NUMERIC(10,2)[])",
            "0A000",
        ),
        ("SELECT id FROM t ORDER BY '{1}'::int[]", "0A000"),
        // 递归 CTE 的形态限制（INTERSECT / 多次自引用 / LIMIT）
        ("WITH RECURSIVE c AS (SELECT 1 INTERSECT SELECT x FROM c) SELECT * FROM c", "0A000"),
        ("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT a.x FROM c a, c b WHERE a.x < 2) SELECT * FROM c", "0A000"),
        ("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c LIMIT 3) SELECT * FROM c", "0A000"),
        // SERIALIZABLE
        ("BEGIN ISOLATION LEVEL SERIALIZABLE", "0A000"),
        // 依赖 pg_dump 的系统函数
        ("SELECT pg_get_functiondef(1)", "42883"),
    ];
    for (sql, expected) in cases {
        match session.execute(sql, &[]) {
            Ok(_) => panic!("expected error for {sql}, got success"),
            Err(error) => assert_eq!(error.sqlstate(), *expected, "statement: {sql}"),
        }
    }
}
