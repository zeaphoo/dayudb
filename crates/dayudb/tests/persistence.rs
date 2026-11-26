use std::sync::Arc;

use dayudb::{Database, Value};
use dayudb_storage::Error as StorageError;

#[test]
fn data_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let database = Database::open(dir.path()).unwrap();
        let mut session = database.connect();
        session
            .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
            .unwrap();
        session
            .execute("INSERT INTO t VALUES (1, 'alice'), (2, 'bob')", &[])
            .unwrap();
    }
    {
        let database = Database::open(dir.path()).unwrap();
        let mut session = database.connect();
        let result = session
            .execute("SELECT id, name FROM t ORDER BY id", &[])
            .unwrap();
        assert_eq!(
            result.rows,
            vec![
                vec![Value::BigInt(1), Value::Text("alice".into())],
                vec![Value::BigInt(2), Value::Text("bob".into())],
            ]
        );
    }
}

#[test]
fn rolling_back_does_not_persist() {
    let dir = tempfile::tempdir().unwrap();
    {
        let database = Database::open(dir.path()).unwrap();
        let mut session = database.connect();
        session
            .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
            .unwrap();
        session.execute("BEGIN", &[]).unwrap();
        session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
        session.execute("ROLLBACK", &[]).unwrap();
    }
    let database = Database::open(dir.path()).unwrap();
    let mut session = database.connect();
    assert!(session
        .execute("SELECT * FROM t", &[])
        .unwrap()
        .rows
        .is_empty());
}

#[test]
fn second_process_cannot_open_same_directory() {
    let dir = tempfile::tempdir().unwrap();
    let _database = Database::open(dir.path()).unwrap();
    match Database::open(dir.path()) {
        Err(dayudb::OpenError::Storage(StorageError::LockConflict)) => {}
        Ok(_) => panic!("expected lock conflict, got a database handle"),
        Err(other) => panic!("expected lock conflict, got {other}"),
    }
}

#[test]
fn concurrent_sessions_can_insert() {
    let dir = tempfile::tempdir().unwrap();
    let database = Arc::new(Database::open(dir.path()).unwrap());
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();

    let mut handles = Vec::new();
    for thread in 0..4 {
        let database = Arc::clone(&database);
        handles.push(std::thread::spawn(move || {
            let mut session = database.connect();
            for offset in 0..25 {
                let id = thread * 25 + offset;
                session
                    .execute(&format!("INSERT INTO t VALUES ({id})"), &[])
                    .unwrap_or_else(|error| panic!("insert {id}: {error}"));
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }

    let mut session = database.connect();
    let result = session.execute("SELECT id FROM t", &[]).unwrap();
    assert_eq!(result.rows.len(), 100);
}
