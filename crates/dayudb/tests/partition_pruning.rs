//! 分区裁剪：父表 `SELECT`/`UPDATE`/`DELETE` 只扫描可能命中的子表。
//!
//! 设计见 `openspec/changes/2026-12-10-partition-pruning/design.md`。
//! `Session::scan_rows()` 返回最近一条语句从存储读取的行数，用来断言裁剪是否生效。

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

fn range_setup() -> (tempfile::TempDir, Database, Session) {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE m (id BIGINT, v TEXT, PRIMARY KEY (id)) PARTITION BY RANGE (id)",
            &[],
        )
        .unwrap();
    for (name, from, to) in [("m1", 0, 100), ("m2", 100, 200), ("m3", 200, 300)] {
        session
            .execute(
                &format!("CREATE TABLE {name} PARTITION OF m FOR VALUES FROM ({from}) TO ({to})"),
                &[],
            )
            .unwrap();
    }
    // 每个分区各一行：整表扫描 = 3 行。
    session
        .execute("INSERT INTO m VALUES (5,'a'),(150,'b'),(250,'c')", &[])
        .unwrap();
    (dir, database, session)
}

#[test]
fn equality_prunes_to_one_partition() {
    let (_dir, _database, mut session) = range_setup();
    assert_eq!(
        rows(&mut session, "SELECT id FROM m WHERE id = 150"),
        vec![vec!["150"]]
    );
    assert_eq!(session.scan_rows(), 1, "只应扫描 m2");

    // 不在任何分区的值：裁剪后零扫描。
    assert!(rows(&mut session, "SELECT id FROM m WHERE id = 100000").is_empty());
    assert_eq!(session.scan_rows(), 0);
}

#[test]
fn range_and_in_prune_correctly() {
    let (_dir, _database, mut session) = range_setup();
    assert_eq!(
        rows(
            &mut session,
            "SELECT id FROM m WHERE id >= 100 AND id < 200"
        ),
        vec![vec!["150"]]
    );
    assert_eq!(session.scan_rows(), 1);

    assert_eq!(
        rows(
            &mut session,
            "SELECT id FROM m WHERE id IN (5, 250) ORDER BY id"
        ),
        vec![vec!["5"], vec!["250"]]
    );
    assert_eq!(session.scan_rows(), 2, "m1 + m3");

    // 两个等值条件互相矛盾：结果为空，且不应扫描任何分区。
    assert!(rows(&mut session, "SELECT id FROM m WHERE id = 5 AND id = 250").is_empty());
    assert_eq!(session.scan_rows(), 0);
}

#[test]
fn unrecognized_filters_are_conservative() {
    let (_dir, _database, mut session) = range_setup();
    // OR 涉及分区键：不裁剪。
    assert_eq!(
        rows(
            &mut session,
            "SELECT id FROM m WHERE id = 150 OR id = 5 ORDER BY id"
        ),
        vec![vec!["5"], vec!["150"]]
    );
    assert_eq!(session.scan_rows(), 3);
    // 非分区键条件：不裁剪。
    assert_eq!(
        rows(&mut session, "SELECT id FROM m WHERE v = 'b'"),
        vec![vec!["150"]]
    );
    assert_eq!(session.scan_rows(), 3);
    // 参数化条件按参数值裁剪。
    let result = session
        .query(
            "SELECT id FROM m WHERE id = $1",
            &[dayudb::Value::BigInt(150)],
        )
        .unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(session.scan_rows(), 1);
}

#[test]
fn update_and_delete_are_correct_with_pruning() {
    let (_dir, _database, mut session) = range_setup();
    let updated = session
        .execute("UPDATE m SET v = 'x' WHERE id = 250", &[])
        .unwrap();
    assert_eq!(updated.affected, 1);
    assert_eq!(
        rows(&mut session, "SELECT id, v FROM m ORDER BY id"),
        vec![vec!["5", "a"], vec!["150", "b"], vec!["250", "x"],]
    );
    let deleted = session
        .execute("DELETE FROM m WHERE id < 100", &[])
        .unwrap();
    assert_eq!(deleted.affected, 1);
    assert_eq!(
        rows(&mut session, "SELECT id FROM m ORDER BY id"),
        vec![vec!["150"], vec!["250"]]
    );
}

#[test]
fn list_partitioning_prunes_by_value_set() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE sales (id BIGINT, region TEXT, PRIMARY KEY (id)) PARTITION BY LIST (region)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "CREATE TABLE sales_eu PARTITION OF sales FOR VALUES IN ('eu', 'uk')",
            &[],
        )
        .unwrap();
    session
        .execute(
            "CREATE TABLE sales_us PARTITION OF sales FOR VALUES IN ('us')",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO sales VALUES (1,'eu'),(2,'us')", &[])
        .unwrap();

    assert_eq!(
        rows(&mut session, "SELECT id FROM sales WHERE region = 'eu'"),
        vec![vec!["1"]]
    );
    assert_eq!(session.scan_rows(), 1);
    assert_eq!(
        rows(&mut session, "SELECT id FROM sales WHERE region IN ('us')"),
        vec![vec!["2"]]
    );
    assert_eq!(session.scan_rows(), 1);
    // 不存在的取值：全部子表被裁掉。
    assert!(rows(&mut session, "SELECT id FROM sales WHERE region = 'apac'").is_empty());
    assert_eq!(session.scan_rows(), 0);
    // 非分区键条件仍然全量。
    assert_eq!(
        rows(&mut session, "SELECT id FROM sales WHERE id = 2"),
        vec![vec!["2"]]
    );
    assert_eq!(session.scan_rows(), 2);
}

#[test]
fn pruning_does_not_change_results_for_boundary_values() {
    let (_dir, _database, mut session) = range_setup();
    // RANGE 分区边界是 [from, to)：100 属于 m2，200 属于 m3。
    session
        .execute("INSERT INTO m VALUES (100,'edge1'),(200,'edge2')", &[])
        .unwrap();
    assert_eq!(
        rows(&mut session, "SELECT v FROM m WHERE id = 100"),
        vec![vec!["edge1"]]
    );
    assert_eq!(
        rows(&mut session, "SELECT v FROM m WHERE id = 200"),
        vec![vec!["edge2"]]
    );
    // 99 落在 m1，但表里没有 id=99 的行。
    assert!(rows(&mut session, "SELECT v FROM m WHERE id = 99").is_empty());
    // 覆盖边界的区间查询。
    assert_eq!(
        rows(
            &mut session,
            "SELECT id FROM m WHERE id >= 99 AND id <= 200 ORDER BY id"
        ),
        vec![vec!["100"], vec!["150"], vec!["200"]]
    );
}
