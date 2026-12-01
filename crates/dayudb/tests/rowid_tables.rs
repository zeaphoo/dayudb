//! 无主键表：隐藏 rowid 行键（阶段 1）。

use std::sync::Arc;
use std::thread;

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
fn no_pk_table_crud_and_select_star() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE logs (at TEXT, msg TEXT)", &[])
        .unwrap();
    session
        .execute(
            "INSERT INTO logs VALUES ('t1', 'a'), ('t2', 'b'), ('t3', 'c')",
            &[],
        )
        .unwrap();
    assert_eq!(
        session
            .execute("SELECT count(*) FROM logs", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "3"
    );
    let result = session
        .execute("SELECT * FROM logs ORDER BY at", &[])
        .unwrap();
    assert_eq!(result.columns.len(), 2);
    assert_eq!(result.rows[0][1].format(), "a");

    session
        .execute("UPDATE logs SET msg = 'z' WHERE at = 't2'", &[])
        .unwrap();
    assert_eq!(
        session
            .execute("SELECT msg FROM logs WHERE at = 't2'", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "z"
    );
    session
        .execute("DELETE FROM logs WHERE at = 't1'", &[])
        .unwrap();
    assert_eq!(
        session
            .execute("SELECT count(*) FROM logs", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "2"
    );

    let returned = session
        .execute("INSERT INTO logs VALUES ('t4', 'd') RETURNING *", &[])
        .unwrap();
    assert_eq!(returned.columns.len(), 2);
    assert_eq!(returned.rows[0][0].format(), "t4");
}

#[test]
fn no_pk_table_indexes_conflicts_and_alter() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE q (v BIGINT, s TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO q VALUES (1, 'a'), (2, 'b')", &[])
        .unwrap();
    session
        .execute("CREATE UNIQUE INDEX q_v ON q (v)", &[])
        .unwrap();
    let error = session
        .execute("INSERT INTO q VALUES (1, 'dup')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");

    session
        .execute("ALTER TABLE q ALTER COLUMN v TYPE BIGINT", &[])
        .unwrap();
    assert_eq!(
        session
            .execute("SELECT count(*) FROM q WHERE v = 2", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "1"
    );
    session.execute("TRUNCATE q", &[]).unwrap();
    session
        .execute("INSERT INTO q VALUES (9, 'after')", &[])
        .unwrap();
    assert_eq!(
        session.execute("SELECT count(*) FROM q", &[]).unwrap().rows[0][0].format(),
        "1"
    );
    session.execute("DROP TABLE q", &[]).unwrap();
    session.execute("CREATE TABLE q (v BIGINT)", &[]).unwrap();
    session.execute("INSERT INTO q VALUES (1)", &[]).unwrap();
    assert_eq!(
        session.execute("SELECT count(*) FROM q", &[]).unwrap().rows[0][0].format(),
        "1"
    );
}

#[test]
fn no_pk_table_copy_and_concurrency() {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE events (id BIGINT, v TEXT)", &[])
        .unwrap();
    let path = dir.path().join("events.tsv");
    std::fs::write(&path, "1\ta\n2\tb\n").unwrap();
    session
        .execute(&format!("COPY events FROM '{}'", path.display()), &[])
        .unwrap();
    assert_eq!(
        session
            .execute("SELECT count(*) FROM events", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "2"
    );

    let database = Arc::new(database);
    let mut handles = Vec::new();
    for worker in 0..4 {
        let database = Arc::clone(&database);
        handles.push(thread::spawn(move || {
            let mut session = database.connect();
            for index in 0..20 {
                session
                    .execute(
                        &format!(
                            "INSERT INTO events VALUES ({}, 'w{worker}-{index}')",
                            worker * 100 + index
                        ),
                        &[],
                    )
                    .unwrap();
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(
        session
            .execute("SELECT count(*) FROM events", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "82"
    );
}

#[test]
fn partitioned_table_without_pk_is_supported() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE p (id BIGINT) PARTITION BY RANGE (id)", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO p VALUES (1), (2)", &[])
        .unwrap();
    session
        .execute("UPDATE p SET id = 3 WHERE id = 2", &[])
        .unwrap();
    session.execute("DELETE FROM p WHERE id = 1", &[]).unwrap();
    assert_eq!(
        session
            .execute("SELECT id FROM p ORDER BY id", &[])
            .unwrap()
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>(),
        vec!["3"]
    );
}

#[test]
fn create_table_as_select() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE src (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO src VALUES (1, 'a'), (2, 'b')", &[])
        .unwrap();
    session
        .execute("CREATE TABLE dst AS SELECT id, name FROM src", &[])
        .unwrap();
    assert_eq!(
        session
            .execute("SELECT count(*) FROM dst", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "2"
    );
    let result = session.execute("SELECT * FROM dst", &[]).unwrap();
    assert_eq!(result.columns.len(), 2);

    session
        .execute("CREATE TABLE IF NOT EXISTS dst AS SELECT 1 AS x", &[])
        .unwrap();
    assert_eq!(
        session
            .execute("SELECT count(*) FROM dst", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "2"
    );

    session
        .execute("CREATE TABLE nums AS SELECT 1::BIGINT AS n", &[])
        .unwrap();
    assert_eq!(
        session.execute("SELECT n FROM nums", &[]).unwrap().rows[0][0].format(),
        "1"
    );
}
