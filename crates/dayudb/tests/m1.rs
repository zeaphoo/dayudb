use std::sync::{mpsc, Arc, Barrier};
use std::time::Duration;

use dayudb::{Database, Value};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    (dir, db)
}

fn exec(db: &Database, sql: &str) -> dayudb::QueryResult {
    db.connect()
        .execute(sql, &[])
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

#[test]
fn numeric_temporal_and_bytea() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, amount NUMERIC(8,2), d DATE, tm TIME, ts TIMESTAMP, tz TIMESTAMPTZ, iv INTERVAL, b BYTEA)");
    exec(
        &db,
        "INSERT INTO t VALUES (1, 12.345, DATE '2026-01-02', TIME '03:04:05.5', TIMESTAMP '2026-01-02 03:04:05.123456', TIMESTAMPTZ '2026-01-02 03:04:05', INTERVAL '1 year 2 mons 3 days 04:05:06', BYTEA '\\x00ff10')",
    );
    let result = exec(&db, "SELECT amount, d, tm, ts, tz, iv, b FROM t");
    let row: Vec<String> = result.rows[0].iter().map(Value::format).collect();
    assert_eq!(
        row,
        vec![
            "12.35",
            "2026-01-02",
            "03:04:05.500000",
            "2026-01-02 03:04:05.123456",
            "2026-01-02 03:04:05",
            "14 mons 3 days 04:05:06",
            "\\x00ff10",
        ]
    );
}

#[test]
fn numeric_overflow_and_order() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, n NUMERIC(4,2))",
    );
    exec(
        &db,
        "INSERT INTO t VALUES (1, -10), (2, 2), (3, -1.5), (4, 0)",
    );
    let result = exec(&db, "SELECT n FROM t ORDER BY n");
    let values: Vec<String> = result.rows.iter().map(|row| row[0].format()).collect();
    assert_eq!(values, vec!["-10.00", "-1.50", "0", "2.00"]);
    let error = db
        .connect()
        .execute("INSERT INTO t VALUES (5, 1234.56)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22003");
}

#[test]
fn casts_and_errors() {
    let (_dir, db) = open();
    let mut session = db.connect();
    let result = session
        .execute(
            "SELECT CAST('42' AS BIGINT), CAST(1.9 AS BIGINT), CAST('2026-01-02' AS DATE)",
            &[],
        )
        .unwrap();
    assert_eq!(result.rows[0][0], Value::BigInt(42));
    assert_eq!(result.rows[0][1], Value::BigInt(1));
    assert_eq!(result.rows[0][2].format(), "2026-01-02");

    for (sql, state) in [
        ("SELECT CAST('abc' AS BIGINT)", "22P02"),
        ("SELECT CAST(TRUE AS DATE)", "42846"),
    ] {
        let error = session.execute(sql, &[]).unwrap_err();
        assert_eq!(error.sqlstate(), state, "{sql}");
    }
}

#[test]
fn check_constraints() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, age BIGINT, CONSTRAINT age_ok CHECK (age >= 0))",
    );
    exec(&db, "INSERT INTO t VALUES (1, NULL)");
    let error = db
        .connect()
        .execute("INSERT INTO t VALUES (2, -1)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23514");
    assert!(error.to_string().contains("age_ok"));
    exec(&db, "INSERT INTO t VALUES (2, 10)");
    let error = db
        .connect()
        .execute("UPDATE t SET age = -5 WHERE id = 2", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23514");
}

#[test]
fn composite_constraints() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (a BIGINT, b BIGINT, c TEXT, d TEXT, PRIMARY KEY (a, b), UNIQUE (c, d))",
    );
    exec(
        &db,
        "INSERT INTO t VALUES (1, 2, 'x', NULL), (1, 3, 'x', NULL)",
    );
    let error = db
        .connect()
        .execute("INSERT INTO t VALUES (1, 2, 'y', NULL)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
    exec(&db, "INSERT INTO t VALUES (2, 1, 'x', NULL)");
    assert_eq!(exec(&db, "SELECT a FROM t").rows.len(), 3);
}

#[test]
fn secondary_index_usage_and_maintenance() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT, age BIGINT)",
    );
    exec(
        &db,
        "INSERT INTO t VALUES (1, 'alice', 30), (2, 'bob', 20), (3, 'carol', 20)",
    );
    exec(&db, "CREATE INDEX idx ON t (age, name DESC)");

    let plan = exec(&db, "EXPLAIN SELECT * FROM t WHERE age = 20");
    let text = plan
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Scan"), "{text}");

    let result = exec(&db, "SELECT id FROM t WHERE age = 20 ORDER BY id");
    assert_eq!(result.rows.len(), 2);

    exec(&db, "UPDATE t SET age = 31 WHERE id = 2");
    let result = exec(&db, "SELECT id FROM t WHERE age = 20");
    assert_eq!(result.rows.len(), 1);
    let result = exec(&db, "SELECT id FROM t WHERE age = 31");
    assert_eq!(result.rows.len(), 1);

    exec(&db, "DELETE FROM t WHERE id = 3");
    let result = exec(&db, "SELECT id FROM t WHERE age = 20");
    assert!(result.rows.is_empty());

    let result = exec(&db, "EXPLAIN SELECT * FROM t WHERE name = 'alice'");
    let text = result
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("SeqScan"), "{text}");
}

#[test]
fn unique_index_and_rollback() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, code TEXT)");
    exec(&db, "CREATE UNIQUE INDEX code_idx ON t (code)");
    exec(&db, "INSERT INTO t VALUES (1, 'a'), (2, NULL)");
    let error = db
        .connect()
        .execute("INSERT INTO t VALUES (3, 'a')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
    exec(&db, "INSERT INTO t VALUES (3, NULL)");

    let mut session = db.connect();
    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("INSERT INTO t VALUES (4, 'b')", &[])
        .unwrap();
    session.execute("ROLLBACK", &[]).unwrap();
    exec(&db, "INSERT INTO t VALUES (5, 'b')");
}

#[test]
fn explain_does_not_execute() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    let plan = exec(&db, "EXPLAIN INSERT INTO t VALUES (1)");
    assert!(plan.rows[0][0].format().contains("Insert"));
    assert!(exec(&db, "SELECT * FROM t").rows.is_empty());
}

#[test]
fn isolation_read_committed_and_repeatable_read() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");

    let mut a = db.connect();
    let mut b = db.connect();
    a.execute("BEGIN", &[]).unwrap();
    assert!(a.execute("SELECT * FROM t", &[]).unwrap().rows.is_empty());
    b.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    assert_eq!(a.execute("SELECT * FROM t", &[]).unwrap().rows.len(), 1);
    a.execute("COMMIT", &[]).unwrap();

    a.execute("BEGIN ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    assert_eq!(a.execute("SELECT * FROM t", &[]).unwrap().rows.len(), 1);
    b.execute("INSERT INTO t VALUES (2)", &[]).unwrap();
    assert_eq!(a.execute("SELECT * FROM t", &[]).unwrap().rows.len(), 1);
    a.execute("COMMIT", &[]).unwrap();
    assert_eq!(a.execute("SELECT * FROM t", &[]).unwrap().rows.len(), 2);

    let error = b
        .execute("BEGIN ISOLATION LEVEL SERIALIZABLE", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
}

#[test]
fn savepoints() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    let mut session = db.connect();

    let error = session.execute("SAVEPOINT s", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "25P01");

    session.execute("BEGIN", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.execute("SAVEPOINT s", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (2)", &[]).unwrap();
    session.execute("ROLLBACK TO SAVEPOINT s", &[]).unwrap();
    session.execute("COMMIT", &[]).unwrap();
    let result = exec(&db, "SELECT id FROM t");
    assert_eq!(result.rows, vec![vec![Value::BigInt(1)]]);

    session.execute("BEGIN", &[]).unwrap();
    session.execute("SAVEPOINT s", &[]).unwrap();
    session.execute("RELEASE SAVEPOINT s", &[]).unwrap();
    let error = session.execute("ROLLBACK TO s", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "3B001");
    session.execute("ROLLBACK", &[]).unwrap();
}

#[test]
fn aborted_transaction_rules() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT NOT NULL)",
    );
    let mut session = db.connect();
    session.execute("BEGIN", &[]).unwrap();
    let error = session
        .execute("INSERT INTO t VALUES (1, NULL)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23502");
    let error = session.execute("SELECT * FROM t", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "25P02");
    let error = session.execute("COMMIT", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "25P02");
    assert!(exec(&db, "SELECT * FROM t").rows.is_empty());
}

#[test]
fn for_update_blocks_writer() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, value BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, 0)");
    let db = Arc::new(db);

    let mut reader = db.connect();
    reader.execute("BEGIN", &[]).unwrap();
    reader
        .execute("SELECT * FROM t WHERE id = 1 FOR UPDATE", &[])
        .unwrap();

    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let writer_db = Arc::clone(&db);
    let writer = std::thread::spawn(move || {
        let mut session = writer_db.connect();
        started_tx.send(()).unwrap();
        let result = session.execute("UPDATE t SET value = 1 WHERE id = 1", &[]);
        done_tx.send(result.map(|_| ())).unwrap();
    });
    started_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    if let Ok(result) = done_rx.try_recv() {
        panic!("writer should be blocked, got {result:?}");
    }
    reader.execute("COMMIT", &[]).unwrap();
    let result = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(result.is_ok());
    writer.join().unwrap();
}

#[test]
fn deadlock_is_detected() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, value BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, 0), (2, 0)");
    let db = Arc::new(db);
    let barrier = Arc::new(Barrier::new(2));

    let mut handles = Vec::new();
    for (first, second) in [(1, 2), (2, 1)] {
        let db = Arc::clone(&db);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let mut session = db.connect();
            session.set_lock_timeout(Duration::from_secs(5));
            session.execute("BEGIN", &[]).unwrap();
            session
                .execute(&format!("UPDATE t SET value = 1 WHERE id = {first}"), &[])
                .unwrap();
            barrier.wait();
            let outcome =
                session.execute(&format!("UPDATE t SET value = 2 WHERE id = {second}"), &[]);
            let state = match &outcome {
                Ok(_) => "ok".to_string(),
                Err(error) => error.sqlstate().to_string(),
            };
            let _ = session.execute("COMMIT", &[]);
            state
        }));
    }

    let results: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(
        results
            .iter()
            .filter(|state| state.as_str() == "40P01")
            .count(),
        1,
        "{results:?}"
    );
}

#[test]
fn lock_timeout_returns_55p03() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO t VALUES (1)");
    let db = Arc::new(db);

    let mut holder = db.connect();
    holder.execute("BEGIN", &[]).unwrap();
    holder
        .execute("UPDATE t SET id = 1 WHERE id = 1", &[])
        .unwrap();

    let mut waiter = db.connect();
    waiter.set_lock_timeout(Duration::from_millis(100));
    waiter.execute("BEGIN", &[]).unwrap();
    let error = waiter
        .execute("UPDATE t SET id = 1 WHERE id = 1", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "55P03");
    waiter.execute("ROLLBACK", &[]).unwrap();
    holder.execute("COMMIT", &[]).unwrap();
}

#[test]
fn concurrent_increments_do_not_lose_updates() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, value BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, 0)");
    let db = Arc::new(db);

    let mut handles = Vec::new();
    for _ in 0..4 {
        let db = Arc::clone(&db);
        handles.push(std::thread::spawn(move || {
            let mut session = db.connect();
            for _ in 0..25 {
                loop {
                    session.execute("BEGIN", &[]).unwrap();
                    match session.execute("UPDATE t SET value = value + 1 WHERE id = 1", &[]) {
                        Ok(_) => {
                            session.execute("COMMIT", &[]).unwrap();
                            break;
                        }
                        Err(error) => {
                            let _ = session.execute("ROLLBACK", &[]);
                            assert_eq!(error.sqlstate(), "40001");
                            std::thread::yield_now();
                        }
                    }
                }
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let result = exec(&db, "SELECT value FROM t WHERE id = 1");
    assert_eq!(result.rows[0][0], Value::BigInt(100));
}

#[test]
fn set_transaction_isolation_rules() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    let mut session = db.connect();
    let error = session
        .execute("SET TRANSACTION ISOLATION LEVEL READ COMMITTED", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "25P01");

    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    session.execute("SELECT * FROM t", &[]).unwrap();
    let error = session
        .execute("SET TRANSACTION ISOLATION LEVEL READ COMMITTED", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "25001");
    session.execute("ROLLBACK", &[]).unwrap();
}

#[test]
fn index_and_seq_scan_agree() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, age BIGINT, name TEXT)",
    );
    for id in 0..50 {
        exec(
            &db,
            &format!("INSERT INTO t VALUES ({id}, {}, 'name{}')", id % 7, id % 11),
        );
    }

    let queries = [
        "SELECT id, name FROM t WHERE age = 3 ORDER BY id",
        "SELECT id FROM t WHERE age >= 5 ORDER BY id DESC",
        "SELECT id, age FROM t WHERE name = 'name3' ORDER BY id",
        "SELECT id FROM t WHERE age = 2 AND name = 'name2' ORDER BY id",
    ];

    let seq_results: Vec<dayudb::QueryResult> = queries.iter().map(|sql| exec(&db, sql)).collect();
    exec(&db, "CREATE INDEX t_age ON t (age)");
    exec(&db, "CREATE INDEX t_name ON t (name)");
    let index_results: Vec<dayudb::QueryResult> =
        queries.iter().map(|sql| exec(&db, sql)).collect();
    assert_eq!(seq_results, index_results);
}
