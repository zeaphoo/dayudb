//! R4：单表查询的流式扫描与 `LIMIT` 提前终止。

use std::sync::Arc;

use dayudb::{Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn setup(rows: i64) -> Session {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE big (id BIGINT PRIMARY KEY, name TEXT, flag BOOLEAN)",
            &[],
        )
        .unwrap();
    for id in 0..rows {
        session
            .execute(
                "INSERT INTO big VALUES ($1, $2, $3)",
                &[
                    Value::BigInt(id),
                    Value::Text(format!("row-{id}")),
                    Value::Boolean(id % 2 == 0),
                ],
            )
            .unwrap();
    }
    session
}

fn count(session: &mut Session) -> i64 {
    match &session.query("SELECT count(*) FROM big", &[]).unwrap().rows[0][0] {
        Value::BigInt(value) => *value,
        other => panic!("unexpected count: {other:?}"),
    }
}

#[test]
fn limit_stops_after_one_row() {
    let mut session = setup(1000);
    let result = session.query("SELECT id FROM big LIMIT 1", &[]).unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(session.scan_rows(), 1, "LIMIT 1 只应读取一行");
}

#[test]
fn offset_and_limit_skip_without_materializing_everything() {
    let mut session = setup(1000);
    let result = session
        .query("SELECT id FROM big ORDER BY id LIMIT 0", &[])
        .unwrap();
    assert!(result.rows.is_empty());

    // 无 ORDER BY 的流式路径：OFFSET 5 + LIMIT 2 只读到第 7 行。
    let result = session
        .query("SELECT id FROM big LIMIT 2 OFFSET 5", &[])
        .unwrap();
    assert_eq!(result.rows.len(), 2);
    assert_eq!(session.scan_rows(), 7);
}

#[test]
fn filtered_limit_stops_at_first_match() {
    let mut session = setup(1000);
    let result = session
        .query("SELECT id FROM big WHERE flag = true LIMIT 1", &[])
        .unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(session.scan_rows(), 1);

    // 主键等值走点查，不扫描。
    let result = session
        .query("SELECT id FROM big WHERE id = 500 LIMIT 1", &[])
        .unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(session.scan_rows(), 0);

    // 非主键过滤仍需扫描，命中即停。
    let result = session
        .query("SELECT id FROM big WHERE name = 'row-500' LIMIT 1", &[])
        .unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(session.scan_rows(), 501);
}

#[test]
fn unbounded_scan_still_reads_everything() {
    let mut session = setup(200);
    let result = session.query("SELECT id FROM big", &[]).unwrap();
    assert_eq!(result.rows.len(), 200);
    assert_eq!(session.scan_rows(), 200);
    assert_eq!(count(&mut session), 200);
}

#[test]
fn order_by_and_aggregate_use_materialized_path() {
    let mut session = setup(150);
    let result = session
        .query("SELECT id FROM big ORDER BY id DESC LIMIT 1", &[])
        .unwrap();
    assert_eq!(result.rows[0][0], Value::BigInt(149));
    assert_eq!(session.scan_rows(), 150, "ORDER BY 必须读完整表");

    assert_eq!(count(&mut session), 150);
    assert_eq!(session.scan_rows(), 150);
}

#[test]
fn stream_select_batches_by_keyset() {
    let mut session = setup(25);
    let first = session
        .stream_select("SELECT id FROM big", &[], None, 10)
        .unwrap()
        .expect("simple select should stream");
    assert_eq!(first.rows.len(), 10);
    assert!(!first.done);

    let second = session
        .stream_select("SELECT id FROM big", &[], first.last_key.as_deref(), 10)
        .unwrap()
        .expect("simple select should stream");
    assert_eq!(second.rows.len(), 10);
    assert!(!second.done);

    let third = session
        .stream_select("SELECT id FROM big", &[], second.last_key.as_deref(), 10)
        .unwrap()
        .expect("simple select should stream");
    assert_eq!(third.rows.len(), 5);
    assert!(third.done);

    // 三批拼起来不重复、不遗漏。
    let mut ids: Vec<i64> = Vec::new();
    for batch in [&first, &second, &third] {
        for row in &batch.rows {
            let Value::BigInt(id) = row[0] else {
                panic!("unexpected id");
            };
            ids.push(id);
        }
    }
    assert_eq!(ids, (0..25).collect::<Vec<_>>());
}

#[test]
fn stream_select_rejects_unsupported_shapes() {
    let mut session = setup(5);
    for sql in [
        "SELECT id FROM big ORDER BY id",
        "SELECT count(*) FROM big",
        "SELECT DISTINCT id FROM big",
        "SELECT id FROM big GROUP BY id",
        "SELECT id FROM big LIMIT 1",
    ] {
        assert!(
            session.stream_select(sql, &[], None, 10).unwrap().is_none(),
            "{sql} should fall back to materialized execution"
        );
    }
}
