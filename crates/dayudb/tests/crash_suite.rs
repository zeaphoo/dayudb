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
