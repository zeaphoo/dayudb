//! 运行期数组、集合返回函数与数组聚合。

use std::sync::Arc;

use dayudb::{ArrayKind, ColumnType, Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn setup() -> Session {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT, flag BOOLEAN)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "INSERT INTO t VALUES (1, 'a', true), (2, 'b', false), (3, 'c', true)",
            &[],
        )
        .unwrap();
    session
}

#[test]
fn unnest_expands_rows() {
    let mut session = session();
    let result = session.query("SELECT unnest(ARRAY[1, 2, 3])", &[]).unwrap();
    assert_eq!(
        result.rows,
        vec![
            vec![Value::BigInt(1)],
            vec![Value::BigInt(2)],
            vec![Value::BigInt(3)]
        ]
    );

    // 空数组生成 0 行。
    let result = session.query("SELECT unnest(ARRAY[])", &[]).unwrap();
    assert!(result.rows.is_empty());

    // int2vector 风格文本（兼容 pg_index.indkey）。
    let result = session.query("SELECT unnest('4 5 6')", &[]).unwrap();
    assert_eq!(
        result.rows,
        vec![
            vec![Value::BigInt(4)],
            vec![Value::BigInt(5)],
            vec![Value::BigInt(6)]
        ]
    );
}

#[test]
fn unnest_with_other_columns_repeats() {
    let mut session = setup();
    let result = session
        .query(
            "SELECT id, unnest(ARRAY['x', 'y']) FROM t WHERE id = 1",
            &[],
        )
        .unwrap();
    assert_eq!(
        result.rows,
        vec![
            vec![Value::BigInt(1), Value::Text("x".into())],
            vec![Value::BigInt(1), Value::Text("y".into())]
        ]
    );
}

#[test]
fn generate_subscripts() {
    let mut session = session();
    let result = session
        .query("SELECT generate_subscripts(ARRAY['a', 'b', 'c'], 1)", &[])
        .unwrap();
    assert_eq!(
        result.rows,
        vec![
            vec![Value::BigInt(1)],
            vec![Value::BigInt(2)],
            vec![Value::BigInt(3)]
        ]
    );
}

#[test]
fn any_all_quantified_comparison() {
    let mut session = setup();
    let result = session
        .query(
            "SELECT id FROM t WHERE id = ANY (ARRAY[1, 3]) ORDER BY id",
            &[],
        )
        .unwrap();
    assert_eq!(
        result.rows,
        vec![vec![Value::BigInt(1)], vec![Value::BigInt(3)]]
    );

    let result = session
        .query(
            "SELECT id FROM t WHERE name <> ALL (ARRAY['a']) ORDER BY id",
            &[],
        )
        .unwrap();
    assert_eq!(
        result.rows,
        vec![vec![Value::BigInt(2)], vec![Value::BigInt(3)]]
    );
}

#[test]
fn array_agg_and_ordering() {
    let mut session = setup();
    let result = session.query("SELECT array_agg(name) FROM t", &[]).unwrap();
    assert_eq!(result.rows[0][0], Value::Text("{a,b,c}".into()));

    let result = session
        .query("SELECT array_agg(name ORDER BY name DESC) FROM t", &[])
        .unwrap();
    assert_eq!(result.rows[0][0], Value::Text("{c,b,a}".into()));

    // 类型用于 RowDescription：text[]。
    let columns = session
        .describe("SELECT array_agg(name) FROM t", &[])
        .unwrap()
        .unwrap();
    assert_eq!(columns[0].ty, ColumnType::Array(ArrayKind::Text));
    let columns = session
        .describe("SELECT array_agg(flag) FROM t", &[])
        .unwrap()
        .unwrap();
    assert_eq!(columns[0].ty, ColumnType::Array(ArrayKind::Boolean));
}

#[test]
fn boolean_aggregates() {
    let mut session = setup();
    let result = session
        .query("SELECT bool_and(flag), bool_or(flag) FROM t", &[])
        .unwrap();
    assert_eq!(
        result.rows,
        vec![vec![Value::Boolean(false), Value::Boolean(true)]]
    );
}

#[test]
fn array_literal_quotes_special_values() {
    let mut session = session();
    let result = session
        .query(
            "SELECT array_agg(v) FROM (SELECT unnest(ARRAY['a b', 'c,d', NULL]) AS v) s",
            &[],
        )
        .unwrap();
    assert_eq!(result.rows[0][0], Value::Text("{\"a b\",\"c,d\"}".into()));
}
