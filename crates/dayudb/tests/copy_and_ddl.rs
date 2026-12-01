//! 服务端文件 COPY、schema 授权空操作、TABLESPACE、ALTER TABLE SET、TEMP。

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
fn copy_from_and_to_file() {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    let source = dir.path().join("data.tsv");
    std::fs::write(&source, "1\tone\n2\t\\N\n3\tthree\n").unwrap();
    session
        .execute(&format!("COPY t FROM '{}'", source.display()), &[])
        .unwrap();
    assert_eq!(
        session.execute("SELECT count(*) FROM t", &[]).unwrap().rows[0][0].format(),
        "3"
    );
    assert_eq!(
        session
            .execute("SELECT count(*) FROM t WHERE v IS NULL", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "1"
    );
    let target = dir.path().join("out.tsv");
    session
        .execute(&format!("COPY t TO '{}'", target.display()), &[])
        .unwrap();
    let text = std::fs::read_to_string(target).unwrap();
    assert!(text.contains("1\tone"));
    assert!(text.contains("2\t\\N"));
}

#[test]
fn schema_grant_tablespace_and_alter_set_are_accepted() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("GRANT ALL ON SCHEMA public TO public", &[])
        .unwrap();
    session
        .execute("GRANT SELECT ON ALL TABLES IN SCHEMA public TO public", &[])
        .unwrap();
    session
        .execute("REVOKE ALL ON SCHEMA public FROM public", &[])
        .unwrap();
    session
        .execute("CREATE TABLESPACE ts LOCATION ''", &[])
        .unwrap();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY) TABLESPACE ts", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t SET (fillfactor = 70)", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t RESET (fillfactor)", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t SET TABLESPACE ts", &[])
        .unwrap();
    session.execute("DROP TABLESPACE ts", &[]).unwrap();
    session
        .execute("SET allow_in_place_tablespaces = true", &[])
        .unwrap();
}

#[test]
fn temp_tables_are_accepted() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TEMP TABLE tt (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("INSERT INTO tt VALUES (1)", &[]).unwrap();
    assert_eq!(
        session
            .execute("SELECT count(*) FROM tt", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "1"
    );
    session.execute("DROP TABLE tt", &[]).unwrap();
}
