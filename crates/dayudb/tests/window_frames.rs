//! 窗口帧子句（`ROWS` / `RANGE` / `GROUPS`）。
//!
//! 语义见 `openspec/changes/2026-12-06-window-frames/design.md`。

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

fn setup() -> (tempfile::TempDir, Database, Session) {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session
        .execute(
            "INSERT INTO t VALUES (1,10),(2,20),(3,30),(4,40),(5,50)",
            &[],
        )
        .unwrap();
    (dir, database, session)
}

#[test]
fn rows_frame_sliding_and_prefix() {
    let (_dir, _database, mut session) = setup();
    // 滑动窗口：前后各 1 行。
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY id ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING) FROM t",
            0
        ),
        ["30", "60", "90", "120", "90"]
    );
    // 前缀帧（`ROWS UNBOUNDED PRECEDING` 等价 `BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW`）。
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY id ROWS UNBOUNDED PRECEDING) FROM t",
            0
        ),
        ["10", "30", "60", "100", "150"]
    );
    // 整分区。
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY id ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING) FROM t",
            0
        ),
        ["150", "150", "150", "150", "150"]
    );
    // 向后看。
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY id ROWS BETWEEN CURRENT ROW AND 2 FOLLOWING) FROM t",
            0
        ),
        ["60", "90", "120", "90", "50"]
    );
    // 移动平均与 count 空帧边界（没有 ORDER BY 时按物理行）。
    assert_eq!(
        column(
            &mut session,
            "SELECT avg(v) OVER (ORDER BY id ROWS BETWEEN 2 PRECEDING AND CURRENT ROW) FROM t",
            0
        ),
        ["10", "15", "20", "30", "40"]
    );
    assert_eq!(
        column(
            &mut session,
            "SELECT count(*) OVER (ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING) FROM t",
            0
        ),
        ["2", "3", "3", "3", "2"]
    );
}

#[test]
fn range_frame_uses_key_values() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v RANGE BETWEEN 10 PRECEDING AND CURRENT ROW) FROM t",
            0
        ),
        ["10", "30", "50", "70", "90"]
    );
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v RANGE BETWEEN CURRENT ROW AND UNBOUNDED FOLLOWING) FROM t",
            0
        ),
        ["150", "140", "120", "90", "50"]
    );
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v RANGE BETWEEN 15 PRECEDING AND 15 FOLLOWING) FROM t",
            0
        ),
        ["30", "60", "90", "120", "90"]
    );
    // DESC：PRECEDING 是更大的键。
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v DESC RANGE BETWEEN 10 PRECEDING AND CURRENT ROW) FROM t ORDER BY 1",
            0
        ),
        ["30", "50", "50", "70", "90"]
    );
}

#[test]
fn range_frame_peers_are_treated_as_current_row() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE g (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO g VALUES (1,10),(2,10),(3,20),(4,30)", &[])
        .unwrap();
    // CURRENT ROW 在 RANGE 里包含所有 peer。
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v RANGE CURRENT ROW) FROM g ORDER BY id",
            0
        ),
        ["20", "20", "20", "30"]
    );
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) FROM g ORDER BY id",
            0
        ),
        ["20", "20", "20", "30"]
    );
}

#[test]
fn groups_frame_offsets_peer_groups() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE g (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO g VALUES (1,10),(2,10),(3,20),(4,30)", &[])
        .unwrap();
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v GROUPS BETWEEN 1 PRECEDING AND CURRENT ROW) FROM g ORDER BY id",
            0
        ),
        ["20", "20", "40", "50"]
    );
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v GROUPS BETWEEN CURRENT ROW AND 1 FOLLOWING) FROM g ORDER BY id",
            0
        ),
        ["40", "40", "50", "30"]
    );
}

#[test]
fn rank_functions_ignore_frames() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE g (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO g VALUES (1,10),(2,10),(3,20),(4,30)", &[])
        .unwrap();
    assert_eq!(
        rows(
            &mut session,
            "SELECT rank() OVER (ORDER BY v ROWS 1 PRECEDING), dense_rank() OVER (ORDER BY v GROUPS 2 PRECEDING) FROM g ORDER BY id"
        ),
        vec![
            vec!["1", "1"],
            vec!["1", "1"],
            vec!["3", "2"],
            vec!["4", "3"],
        ]
    );
}

#[test]
fn frame_validation_errors() {
    let (_dir, _database, mut session) = setup();
    // 解析期非法组合
    for sql in [
        "SELECT sum(v) OVER (ORDER BY v ROWS BETWEEN UNBOUNDED FOLLOWING AND CURRENT ROW) FROM t",
        "SELECT sum(v) OVER (ORDER BY v ROWS BETWEEN CURRENT ROW AND UNBOUNDED PRECEDING) FROM t",
        "SELECT sum(v) OVER (ORDER BY v ROWS BETWEEN 1 FOLLOWING AND CURRENT ROW) FROM t",
        "SELECT sum(v) OVER (ORDER BY v ROWS BETWEEN CURRENT ROW AND 1 PRECEDING) FROM t",
    ] {
        assert_eq!(error_code(&mut session, sql), "42P20", "{sql}");
    }
    for sql in [
        "SELECT sum(v) OVER (ORDER BY v ROWS BETWEEN 2 FOLLOWING AND 1 FOLLOWING) FROM t",
        "SELECT sum(v) OVER (ORDER BY v ROWS BETWEEN 1 PRECEDING AND 2 PRECEDING) FROM t",
    ] {
        assert_eq!(error_code(&mut session, sql), "22013", "{sql}");
    }
    // RANGE 偏移帧的限制
    assert_eq!(
        error_code(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v, id RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) FROM t"
        ),
        "0A000"
    );
    assert_eq!(
        error_code(
            &mut session,
            "SELECT sum(v) OVER (ORDER BY v::text RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) FROM t"
        ),
        "0A000"
    );
}

#[test]
fn frame_without_order_by_uses_physical_rows() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING) FROM t ORDER BY id",
            0
        ),
        ["30", "60", "90", "120", "90"]
    );
    // 无 ORDER BY 的 GROUPS/RANGE CURRENT ROW 视为整分区。
    assert_eq!(
        column(
            &mut session,
            "SELECT sum(v) OVER (GROUPS CURRENT ROW) FROM t ORDER BY id",
            0
        ),
        ["150", "150", "150", "150", "150"]
    );
}
