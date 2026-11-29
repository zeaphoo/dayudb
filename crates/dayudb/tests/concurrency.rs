//! 并发正确性：唯一约束、序列、并发写入。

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
fn concurrent_inserts_are_all_visible() {
    let (_dir, database) = open();
    let database = Arc::new(database);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();

    let mut handles = Vec::new();
    for worker in 0..4 {
        let database = Arc::clone(&database);
        handles.push(thread::spawn(move || {
            let mut session = database.connect();
            for index in 0..50 {
                let id = worker * 100 + index;
                session
                    .execute(&format!("INSERT INTO t VALUES ({id}, 'w{worker}')"), &[])
                    .unwrap();
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(
        session.execute("SELECT count(*) FROM t", &[]).unwrap().rows[0][0].format(),
        "200"
    );
}

#[test]
fn unique_constraint_holds_under_race() {
    let (_dir, database) = open();
    let database = Arc::new(database);
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT UNIQUE)",
            &[],
        )
        .unwrap();

    let mut handles = Vec::new();
    for worker in 0..8 {
        let database = Arc::clone(&database);
        handles.push(thread::spawn(move || {
            let mut session = database.connect();
            session
                .execute(&format!("INSERT INTO t VALUES ({worker}, 42)"), &[])
                .map(|_| true)
                .unwrap_or(false)
        }));
    }
    let successes = handles
        .into_iter()
        .filter(|_| true)
        .map(|handle| handle.join().unwrap())
        .filter(|ok| *ok)
        .count();
    assert_eq!(successes, 1);
    assert_eq!(
        session
            .execute("SELECT count(*) FROM t WHERE v = 42", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "1"
    );
}

#[test]
fn serial_produces_unique_ids_under_concurrency() {
    let (_dir, database) = open();
    let database = Arc::new(database);
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id SERIAL PRIMARY KEY, v TEXT)", &[])
        .unwrap();

    let mut handles = Vec::new();
    for worker in 0..4 {
        let database = Arc::clone(&database);
        handles.push(thread::spawn(move || {
            let mut session = database.connect();
            for _ in 0..25 {
                session
                    .execute(&format!("INSERT INTO t (v) VALUES ('w{worker}')"), &[])
                    .unwrap();
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(
        session.execute("SELECT count(*) FROM t", &[]).unwrap().rows[0][0].format(),
        "100"
    );
    assert_eq!(
        session
            .execute("SELECT count(*) FROM (SELECT DISTINCT id FROM t) d", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "100"
    );
}
