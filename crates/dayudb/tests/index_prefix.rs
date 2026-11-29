//! 索引前缀裁剪：首列等值时只扫描匹配前缀。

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

#[test]
fn equality_scan_reads_only_matching_prefix() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, k BIGINT)", &[])
        .unwrap();
    let values = (1..=400)
        .map(|id| format!("({id}, {id})"))
        .collect::<Vec<_>>()
        .join(",");
    session
        .execute(&format!("INSERT INTO t VALUES {values}"), &[])
        .unwrap();
    session.execute("CREATE INDEX k_idx ON t (k)", &[]).unwrap();

    assert_eq!(
        value(&mut session, "SELECT count(*) FROM t WHERE k = 250"),
        "1"
    );
    let equality_scanned = session.scan_rows();
    assert!(
        equality_scanned < 50,
        "equality scan read {equality_scanned} index entries"
    );

    assert_eq!(
        value(&mut session, "SELECT count(*) FROM t WHERE k > 0"),
        "400"
    );
    assert!(
        session.scan_rows() >= 300,
        "range scan read only {} entries",
        session.scan_rows()
    );
}
