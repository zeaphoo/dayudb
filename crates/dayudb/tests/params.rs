//! `$n` 参数类型推断：比较、赋值、CAST、IN 列表。

use std::sync::Arc;

use dayudb::{ColumnType, Session};
use dayudb_storage::{Engine, MemoryEngine};

fn setup() -> Session {
    let mut session = Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>);
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT, amount NUMERIC(10,2), d DATE)",
            &[],
        )
        .unwrap();
    session
}

#[test]
fn infers_from_comparison_and_assignment() {
    let mut session = setup();

    assert_eq!(
        session
            .infer_parameter_types("SELECT id FROM t WHERE id = $1", 1)
            .unwrap(),
        vec![ColumnType::BigInt]
    );
    assert_eq!(
        session
            .infer_parameter_types("SELECT id FROM t WHERE name = $1", 1)
            .unwrap(),
        vec![ColumnType::Text]
    );
    assert_eq!(
        session
            .infer_parameter_types("INSERT INTO t (id, amount) VALUES ($1, $2)", 2)
            .unwrap(),
        vec![
            ColumnType::BigInt,
            ColumnType::Numeric {
                precision: 10,
                scale: 2
            }
        ]
    );
    assert_eq!(
        session
            .infer_parameter_types("UPDATE t SET d = $1 WHERE id = $2", 2)
            .unwrap(),
        vec![ColumnType::Date, ColumnType::BigInt]
    );
    assert_eq!(
        session
            .infer_parameter_types("DELETE FROM t WHERE d = $1", 1)
            .unwrap(),
        vec![ColumnType::Date]
    );
}

#[test]
fn infers_from_cast_and_in_list() {
    let mut session = setup();

    assert_eq!(
        session
            .infer_parameter_types("SELECT CAST($1 AS DATE)", 1)
            .unwrap(),
        vec![ColumnType::Date]
    );
    assert_eq!(
        session
            .infer_parameter_types("SELECT id FROM t WHERE d IN ($1, $2)", 2)
            .unwrap(),
        vec![ColumnType::Date, ColumnType::Date]
    );
    // 没有上下文时回落为 TEXT。
    assert_eq!(
        session.infer_parameter_types("SELECT $1", 1).unwrap(),
        vec![ColumnType::Text]
    );
}
