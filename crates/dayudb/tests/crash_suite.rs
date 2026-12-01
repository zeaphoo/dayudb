//! 崩溃恢复套件：子进程在提交后中止，父进程重启并校验可读性。
//!
//! 通过 `DAYUDB_CRASH_AFTER_COMMIT`（Fjall 引擎在 persist 之后 abort）模拟掉电。

use std::process::Command;

use dayudb::{AuditMode, Database, Durability, Options};

#[test]
fn crash_child_mode() {
    let Ok(dir) = std::env::var("CRASH_CHILD_PATH") else {
        return;
    };
    let limit: i64 = std::env::var("CRASH_LIMIT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(20);
    let database = Database::open_with(
        std::path::Path::new(&dir),
        Options {
            durability: Durability::Sync,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE IF NOT EXISTS crash (id BIGINT PRIMARY KEY, v TEXT)",
            &[],
        )
        .unwrap();
    // DDL 之后才开启“提交后崩溃”，确保崩溃发生在数据写入阶段。
    unsafe {
        std::env::set_var("DAYUDB_CRASH_AFTER_COMMIT", "1");
    }
    for id in 1..=limit {
        session
            .execute(&format!("INSERT INTO crash VALUES ({id}, 'x')"), &[])
            .unwrap();
    }
}

#[test]
fn reopen_after_crash_is_consistent() {
    for round in 0..10 {
        let dir = tempfile::tempdir().unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_child_mode", "--nocapture"])
            .env("CRASH_CHILD_PATH", dir.path())
            .env("CRASH_LIMIT", (round + 1).to_string())
            .env("DAYUDB_CRASH_AFTER_COMMIT", "1")
            .status()
            .unwrap();
        assert!(!status.success(), "child should abort, round {round}");

        let database = Database::open_with(
            dir.path(),
            Options {
                durability: Durability::Sync,
                max_txn_age: None,
                audit: AuditMode::Off,
            },
        )
        .unwrap();
        let mut session = database.connect();
        let count = session
            .execute("SELECT count(*) FROM crash", &[])
            .unwrap()
            .rows[0][0]
            .format()
            .parse::<i64>()
            .unwrap();
        assert!(
            (0..=round + 1).contains(&count),
            "count {count}, round {round}"
        );
        assert_eq!(
            session
                .execute("SELECT count(*) FROM crash WHERE v = 'x'", &[])
                .unwrap()
                .rows[0][0]
                .format(),
            count.to_string()
        );

        // 恢复后可以继续写入。
        let mut session = database.connect();
        session
            .execute("INSERT INTO crash VALUES (1000, 'y')", &[])
            .unwrap();
        assert_eq!(
            session
                .execute("SELECT v FROM crash WHERE id = 1000", &[])
                .unwrap()
                .rows[0][0]
                .format(),
            "y"
        );
    }
}

#[test]
fn crash_child_no_pk_mode() {
    let Ok(dir) = std::env::var("CRASH_NOPK_PATH") else {
        return;
    };
    let limit: i64 = std::env::var("CRASH_LIMIT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(20);
    let database = Database::open_with(
        std::path::Path::new(&dir),
        Options {
            durability: Durability::Sync,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE IF NOT EXISTS crash_nopk (v BIGINT)", &[])
        .unwrap();
    unsafe {
        std::env::set_var("DAYUDB_CRASH_AFTER_COMMIT", "1");
    }
    for value in 1..=limit {
        session
            .execute(&format!("INSERT INTO crash_nopk VALUES ({value})"), &[])
            .unwrap();
    }
}

#[test]
fn reopen_no_pk_after_crash_keeps_rowid() {
    for round in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_child_no_pk_mode", "--nocapture"])
            .env("CRASH_NOPK_PATH", dir.path())
            .env("CRASH_LIMIT", (round + 1).to_string())
            .env("DAYUDB_CRASH_AFTER_COMMIT", "1")
            .status()
            .unwrap();
        assert!(!status.success(), "child should abort, round {round}");

        let database = Database::open_with(
            dir.path(),
            Options {
                durability: Durability::Sync,
                max_txn_age: None,
                audit: AuditMode::Off,
            },
        )
        .unwrap();
        let mut session = database.connect();
        // 中止可能发生在持久化前后：要么 0 行，要么 1 行；但行与 rowid 计数器必须一致，
        // 否则恢复后插入会覆盖已存在的行。
        let recovered = session
            .execute("SELECT count(*) FROM crash_nopk", &[])
            .unwrap()
            .rows[0][0]
            .format();
        assert!(recovered == "0" || recovered == "1", "round {round}");
        session
            .execute("INSERT INTO crash_nopk VALUES (999)", &[])
            .unwrap();
        let values = session
            .execute("SELECT v FROM crash_nopk ORDER BY v", &[])
            .unwrap()
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>();
        let expected: Vec<String> = if recovered == "0" {
            vec!["999".into()]
        } else {
            vec!["1".into(), "999".into()]
        };
        assert_eq!(values, expected, "round {round}");
    }
}
