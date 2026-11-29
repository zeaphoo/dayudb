//! 嵌入式 API 不依赖服务端：打开、建表、查询、Describe、flush、重开。

use dayudb::{AuditMode, Database, Durability, Options};

#[test]
fn embedded_api_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    {
        let database = Database::open_with(
            dir.path(),
            Options {
                durability: Durability::Buffered,
                max_txn_age: None,
                audit: AuditMode::Off,
            },
        )
        .unwrap();
        let mut session = database.connect();
        session
            .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
            .unwrap();
        session
            .execute("INSERT INTO t VALUES (1, 'a')", &[])
            .unwrap();
        let result = session
            .execute("SELECT v FROM t WHERE id = 1", &[])
            .unwrap();
        assert_eq!(result.rows[0][0].format(), "a");

        let columns = session
            .describe("SELECT id, v FROM t", &[])
            .unwrap()
            .unwrap();
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0].name, "id");

        let batch = session
            .stream_select("SELECT id, v FROM t", &[], None, 10)
            .unwrap()
            .expect("single-table select should stream");
        assert_eq!(batch.rows.len(), 1);
        database.flush().unwrap();
    }
    {
        let database = Database::open(dir.path()).unwrap();
        let mut session = database.connect();
        assert_eq!(
            session.execute("SELECT count(*) FROM t", &[]).unwrap().rows[0][0].format(),
            "1"
        );
    }
}
