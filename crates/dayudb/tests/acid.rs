//! ACID 一致性套件：原子性 / 一致性 / 隔离 / 持久性。
//!
//! 契约与不承诺项见 `docs/acid.md`。本文件是那份文档的验收依据：每条断言对应文档里的一行。
//!
//! 资源约定（防止把主机拖死）：所有用例的行数 ≤ 300、单值 ≤ 64 字节、临时目录自动回收；
//! 跑测试请用 `scripts/test-mem`（默认 4 GiB 地址空间上限）。

use std::process::Command;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use dayudb::{AuditMode, Database, Durability, Error, Options, Session};

fn open_with(durability: Durability) -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open_with(
        dir.path(),
        Options {
            durability,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    (dir, database)
}

fn open() -> (tempfile::TempDir, Database) {
    open_with(Durability::Buffered)
}

fn scalar(session: &mut Session, sql: &str) -> String {
    session.query(sql, &[]).unwrap().rows[0][0].format()
}

fn count(session: &mut Session, sql: &str) -> i64 {
    scalar(session, sql).parse().unwrap()
}

fn sqlstate(result: &Result<dayudb::QueryResult, Error>) -> &str {
    result.as_ref().err().map(Error::sqlstate).unwrap_or("")
}

// ---------------------------------------------------------------------------
// A. 原子性：语句/事务要么全部生效，要么完全不生效
// ---------------------------------------------------------------------------

#[test]
fn atomic_failed_statement_leaves_no_partial_rows() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (1, 1)", &[]).unwrap();

    // 第三行类型非法：前两行不得残留。
    let result = session.execute(
        "INSERT INTO t VALUES (2, 2), (3, 3), (4, 'not-a-number')",
        &[],
    );
    assert_eq!(sqlstate(&result), "22P02");
    assert_eq!(count(&mut session, "SELECT count(*) FROM t"), 1);

    // 嵌入式 `execute` 只接受单条语句：多语句串必须整体拒绝，不能执行前半段。
    let result = session.execute(
        "INSERT INTO t VALUES (10, 10); INSERT INTO t VALUES (11, 11);",
        &[],
    );
    assert_eq!(sqlstate(&result), "42601");
    assert_eq!(count(&mut session, "SELECT count(*) FROM t"), 1);
}

#[test]
fn atomic_savepoint_recovers_statement_failure() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (1, 1)", &[]).unwrap();

    session.execute("BEGIN", &[]).unwrap();
    session.execute("SAVEPOINT s1", &[]).unwrap();
    let result = session.execute("INSERT INTO t VALUES (2, 2), (3, 'bad')", &[]);
    assert_eq!(sqlstate(&result), "22P02");
    // 事务已 aborted：除事务控制外一律 25P02。
    assert_eq!(
        sqlstate(&session.execute("SELECT 1", &[])),
        "25P02",
        "aborted transaction must reject statements"
    );
    session.execute("ROLLBACK TO SAVEPOINT s1", &[]).unwrap();
    assert_eq!(count(&mut session, "SELECT count(*) FROM t"), 1);
    session.execute("COMMIT", &[]).unwrap();
    assert_eq!(count(&mut session, "SELECT count(*) FROM t"), 1);
}

#[test]
fn atomic_ddl_and_truncate_roll_back() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1), (2)", &[])
        .unwrap();

    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("CREATE TABLE fresh (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute("INSERT INTO fresh VALUES (1)", &[])
        .unwrap();
    session.execute("TRUNCATE t", &[]).unwrap();
    assert_eq!(count(&mut session, "SELECT count(*) FROM t"), 0);
    session.execute("ROLLBACK", &[]).unwrap();

    assert_eq!(
        sqlstate(&session.query("SELECT * FROM fresh", &[])),
        "42P01",
        "DDL must be transactional"
    );
    assert_eq!(count(&mut session, "SELECT count(*) FROM t"), 2);
}

#[test]
fn atomic_cross_table_commit_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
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
        session
            .execute("CREATE TABLE a (id BIGINT PRIMARY KEY)", &[])
            .unwrap();
        session
            .execute(
                "CREATE TABLE b (id BIGINT PRIMARY KEY REFERENCES a(id))",
                &[],
            )
            .unwrap();
        session.execute("BEGIN", &[]).unwrap();
        session.execute("INSERT INTO a VALUES (1)", &[]).unwrap();
        session.execute("INSERT INTO b VALUES (1)", &[]).unwrap();
        session.execute("COMMIT", &[]).unwrap();
    }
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
    assert_eq!(count(&mut session, "SELECT count(*) FROM a"), 1);
    assert_eq!(count(&mut session, "SELECT count(*) FROM b"), 1);
}

/// 子进程：写入 50 行后**不提交**直接 abort。
#[test]
fn atomic_crash_child_uncommitted() {
    let Ok(path) = std::env::var("ACID_CRASH_PATH") else {
        return;
    };
    let database = Database::open_with(
        std::path::Path::new(&path),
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
    session.execute("BEGIN", &[]).unwrap();
    for id in 1..=50 {
        session
            .execute(&format!("INSERT INTO crash VALUES ({id}, 'x')"), &[])
            .unwrap();
    }
    // 不是 COMMIT：模拟进程在提交前被杀。
    std::process::abort();
}

#[test]
fn atomic_crash_before_commit_loses_whole_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "atomic_crash_child_uncommitted", "--nocapture"])
        .env("ACID_CRASH_PATH", dir.path())
        .status()
        .unwrap();
    assert!(!status.success(), "child should abort");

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
    assert_eq!(
        count(&mut session, "SELECT count(*) FROM crash"),
        0,
        "uncommitted rows must not survive a crash"
    );
    session
        .execute("INSERT INTO crash VALUES (1, 'after')", &[])
        .unwrap();
    assert_eq!(count(&mut session, "SELECT count(*) FROM crash"), 1);
}

// ---------------------------------------------------------------------------
// C. 一致性：约束在并发下仍然成立
// ---------------------------------------------------------------------------

#[test]
fn consistency_unique_rejects_rr_writer_with_stale_snapshot() {
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute(
            "CREATE TABLE u (id BIGINT PRIMARY KEY, v BIGINT UNIQUE)",
            &[],
        )
        .unwrap();

    let mut early = database.connect();
    let mut late = database.connect();
    early
        .execute("BEGIN ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    late.execute("BEGIN ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    // early 提交后，late 的快照仍看不到 v=42；唯一性校验必须看最新已提交数据。
    early.execute("INSERT INTO u VALUES (1, 42)", &[]).unwrap();
    early.execute("COMMIT", &[]).unwrap();
    let inserted = late.execute("INSERT INTO u VALUES (2, 42)", &[]);
    assert_eq!(
        sqlstate(&inserted),
        "23505",
        "unique constraint must be checked against latest committed data"
    );
    let _ = late.execute("ROLLBACK", &[]);
    assert_eq!(count(&mut setup, "SELECT count(*) FROM u WHERE v = 42"), 1);
}

#[test]
fn consistency_unique_holds_under_race() {
    for isolation in ["READ COMMITTED", "REPEATABLE READ"] {
        let (_dir, database) = open();
        let mut setup = database.connect();
        setup
            .execute(
                "CREATE TABLE u (id BIGINT PRIMARY KEY, v BIGINT UNIQUE)",
                &[],
            )
            .unwrap();
        let database = Arc::new(database);
        let barrier = Arc::new(Barrier::new(2));
        let mut handles = Vec::new();
        for worker in 0..2u64 {
            let database = Arc::clone(&database);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let mut session = database.connect();
                session
                    .execute(&format!("BEGIN ISOLATION LEVEL {isolation}"), &[])
                    .unwrap();
                barrier.wait();
                let inserted =
                    session.execute(&format!("INSERT INTO u VALUES ({worker}, 42)"), &[]);
                let committed = session.execute("COMMIT", &[]);
                (
                    sqlstate(&inserted).to_string(),
                    sqlstate(&committed).to_string(),
                )
            }));
        }
        for handle in handles {
            let (inserted, committed) = handle.join().unwrap();
            let ok = inserted.is_empty() && committed.is_empty();
            assert!(
                ok || inserted == "23505" || committed == "40001",
                "{isolation}: insert={inserted} commit={committed}"
            );
        }
        assert_eq!(
            count(&mut setup, "SELECT count(*) FROM u WHERE v = 42"),
            1,
            "{isolation}: exactly one row may hold a unique value"
        );
    }
}

#[test]
fn consistency_foreign_key_check_sees_latest_committed_parent() {
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute("CREATE TABLE p (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    setup
        .execute(
            "CREATE TABLE c (id BIGINT PRIMARY KEY, pid BIGINT REFERENCES p(id))",
            &[],
        )
        .unwrap();
    setup.execute("INSERT INTO p VALUES (1)", &[]).unwrap();

    let mut early = database.connect();
    let mut late = database.connect();
    early
        .execute("BEGIN ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    late.execute("BEGIN ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    // late 的快照里父行还在；父行已删除并提交，子行插入必须报 23503。
    early.execute("DELETE FROM p WHERE id = 1", &[]).unwrap();
    early.execute("COMMIT", &[]).unwrap();
    let inserted = late.execute("INSERT INTO c VALUES (1, 1)", &[]);
    assert_eq!(
        sqlstate(&inserted),
        "23503",
        "foreign key must be checked against latest committed data"
    );
    let _ = late.execute("ROLLBACK", &[]);
    assert_eq!(count(&mut setup, "SELECT count(*) FROM c"), 0);
}

#[test]
fn consistency_parent_delete_waits_for_inflight_child_insert() {
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute("CREATE TABLE p (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    setup
        .execute(
            "CREATE TABLE c (id BIGINT PRIMARY KEY, pid BIGINT REFERENCES p(id))",
            &[],
        )
        .unwrap();
    setup.execute("INSERT INTO p VALUES (1)", &[]).unwrap();

    let database = Arc::new(database);
    let mut parent = database.connect();
    parent.execute("BEGIN", &[]).unwrap();
    parent.execute("DELETE FROM p WHERE id = 1", &[]).unwrap();

    let handle = {
        let database = Arc::clone(&database);
        thread::spawn(move || {
            let mut child = database.connect();
            // 父行排他锁被事务持有：子行插入要么等待（父提交后 23503），
            // 要么被锁超时拒绝（55P03）；绝不能提交成功。
            let inserted = child.execute("INSERT INTO c VALUES (1, 1)", &[]);
            let committed = child.execute("COMMIT", &[]);
            (
                sqlstate(&inserted).to_string(),
                sqlstate(&committed).to_string(),
            )
        })
    };
    thread::sleep(Duration::from_millis(150));
    parent.execute("COMMIT", &[]).unwrap();

    let (inserted, committed) = handle.join().unwrap();
    assert!(
        inserted == "23503" || inserted == "55P03",
        "insert={inserted} commit={committed}"
    );
    let mut check = database.connect();
    assert_eq!(count(&mut check, "SELECT count(*) FROM c"), 0);
    assert_eq!(count(&mut check, "SELECT count(*) FROM p"), 0);
}

#[test]
fn consistency_no_dangling_foreign_key_under_race() {
    // 4 个并发子行插入 vs 父行删除；无论谁赢，最终都不能有悬挂外键。
    for round in 0..5 {
        let (_dir, database) = open();
        let mut setup = database.connect();
        setup
            .execute("CREATE TABLE p (id BIGINT PRIMARY KEY)", &[])
            .unwrap();
        setup
            .execute(
                "CREATE TABLE c (id BIGINT PRIMARY KEY, pid BIGINT REFERENCES p(id) ON DELETE CASCADE)",
                &[],
            )
            .unwrap();
        setup.execute("INSERT INTO p VALUES (1)", &[]).unwrap();

        let database = Arc::new(database);
        let mut handles = Vec::new();
        for worker in 0..4u64 {
            let database = Arc::clone(&database);
            handles.push(thread::spawn(move || {
                let mut session = database.connect();
                for row in 0..5u64 {
                    let ok = session
                        .execute(
                            &format!("INSERT INTO c VALUES ({}, 1)", worker * 10 + row),
                            &[],
                        )
                        .is_ok();
                    if !ok {
                        // 父行已删/被锁：停止即可，不重试。
                        break;
                    }
                }
            }));
        }
        let mut parent = database.connect();
        thread::sleep(Duration::from_millis(5));
        let _ = parent.execute("DELETE FROM p WHERE id = 1", &[]);

        for handle in handles {
            handle.join().unwrap();
        }

        let mut check = database.connect();
        assert_eq!(
            count(
                &mut check,
                "SELECT count(*) FROM c WHERE NOT EXISTS (SELECT 1 FROM p WHERE p.id = c.pid)"
            ),
            0,
            "round {round}: dangling foreign key"
        );
    }
}

// ---------------------------------------------------------------------------
// I. 隔离：脏读、不可重复读、丢失更新、级别声明
// ---------------------------------------------------------------------------

#[test]
fn isolation_dirty_read_is_impossible() {
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    setup.execute("INSERT INTO t VALUES (1, 100)", &[]).unwrap();

    let mut writer = database.connect();
    let mut reader = database.connect();
    writer.execute("BEGIN", &[]).unwrap();
    writer
        .execute("UPDATE t SET v = 999 WHERE id = 1", &[])
        .unwrap();
    assert_eq!(scalar(&mut reader, "SELECT v FROM t WHERE id = 1"), "100");
    writer.execute("ROLLBACK", &[]).unwrap();
    assert_eq!(scalar(&mut reader, "SELECT v FROM t WHERE id = 1"), "100");
}

#[test]
fn isolation_read_committed_sees_new_commit_and_uses_latest_row() {
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    setup.execute("INSERT INTO t VALUES (1, 100)", &[]).unwrap();

    let mut left = database.connect();
    let mut right = database.connect();
    left.execute("BEGIN", &[]).unwrap();
    assert_eq!(scalar(&mut left, "SELECT v FROM t WHERE id = 1"), "100");

    right
        .execute("UPDATE t SET v = 200 WHERE id = 1", &[])
        .unwrap();
    // READ COMMITTED：每条语句刷新快照，可见新提交。
    assert_eq!(scalar(&mut left, "SELECT v FROM t WHERE id = 1"), "200");
    // 更新基于最新的已提交行，而不是事务开始时的 100（否则是丢失更新）。
    left.execute("UPDATE t SET v = v + 1 WHERE id = 1", &[])
        .unwrap();
    left.execute("COMMIT", &[]).unwrap();
    assert_eq!(scalar(&mut setup, "SELECT v FROM t WHERE id = 1"), "201");
}

#[test]
fn isolation_repeatable_read_keeps_snapshot() {
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    setup
        .execute("INSERT INTO t VALUES (1, 1), (2, 2)", &[])
        .unwrap();

    let mut reader = database.connect();
    let mut writer = database.connect();
    reader
        .execute("BEGIN ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    assert_eq!(count(&mut reader, "SELECT count(*) FROM t"), 2);
    writer.execute("INSERT INTO t VALUES (3, 3)", &[]).unwrap();
    writer
        .execute("UPDATE t SET v = 99 WHERE id = 1", &[])
        .unwrap();
    // 快照隔离：新行与更新都不可见。
    assert_eq!(count(&mut reader, "SELECT count(*) FROM t"), 2);
    assert_eq!(scalar(&mut reader, "SELECT v FROM t WHERE id = 1"), "1");
    assert_eq!(scalar(&mut reader, "SELECT sum(v) FROM t"), "3");
    reader.execute("COMMIT", &[]).unwrap();
}

#[test]
fn isolation_no_lost_update_under_concurrent_increment() {
    // 8 线程 × 20 次 +1，每次冲突都重试；最终必须恰好 160。
    // 任何丢失更新都会让结果小于 160（读旧值再写回）。
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    setup.execute("INSERT INTO t VALUES (1, 0)", &[]).unwrap();

    let database = Arc::new(database);
    let mut handles = Vec::new();
    for _ in 0..8 {
        let database = Arc::clone(&database);
        handles.push(thread::spawn(move || {
            let mut session = database.connect();
            for _ in 0..20 {
                loop {
                    session.execute("BEGIN", &[]).unwrap();
                    let committed =
                        match session.execute("UPDATE t SET v = v + 1 WHERE id = 1", &[]) {
                            Ok(_) => session.execute("COMMIT", &[]).is_ok(),
                            Err(_) => false,
                        };
                    if committed {
                        break;
                    }
                    let _ = session.execute("ROLLBACK", &[]);
                }
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(scalar(&mut setup, "SELECT v FROM t WHERE id = 1"), "160");
}

#[test]
fn isolation_rr_write_conflict_reports_40001() {
    let (_dir, database) = open();
    let mut setup = database.connect();
    setup
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)", &[])
        .unwrap();
    setup.execute("INSERT INTO t VALUES (1, 100)", &[]).unwrap();

    let mut left = database.connect();
    let mut right = database.connect();
    left.execute("BEGIN ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    right
        .execute("BEGIN ISOLATION LEVEL REPEATABLE READ", &[])
        .unwrap();
    left.execute("UPDATE t SET v = v + 1 WHERE id = 1", &[])
        .unwrap();
    left.execute("COMMIT", &[]).unwrap();
    let updated = right.execute("UPDATE t SET v = v + 1 WHERE id = 1", &[]);
    let committed = right.execute("COMMIT", &[]);
    // 冲突可能在 UPDATE（等待行锁后）或 COMMIT（before-image 校验）暴露，两者都可重试。
    assert!(
        sqlstate(&updated) == "40001" || sqlstate(&committed) == "40001",
        "update={} commit={}",
        sqlstate(&updated),
        sqlstate(&committed)
    );
    assert_eq!(scalar(&mut setup, "SELECT v FROM t WHERE id = 1"), "101");
}

#[test]
fn isolation_serializable_is_rejected_explicitly() {
    let (_dir, database) = open();
    let mut session = database.connect();
    assert_eq!(
        sqlstate(&session.execute("BEGIN ISOLATION LEVEL SERIALIZABLE", &[])),
        "0A000"
    );
    // 事务外：`SERIALIZABLE` 在检查事务状态前就被拒绝（0A000）；
    // 其它隔离级别在事务外返回 25P01。
    assert_eq!(
        sqlstate(&session.execute("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE", &[])),
        "0A000"
    );
    assert_eq!(
        sqlstate(&session.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ", &[])),
        "25P01"
    );
    session.execute("BEGIN", &[]).unwrap();
    assert_eq!(
        sqlstate(&session.execute("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE", &[])),
        "0A000"
    );
    session.execute("ROLLBACK", &[]).unwrap();
}

#[test]
fn isolation_level_cannot_change_after_statement() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session.execute("BEGIN", &[]).unwrap();
    assert_eq!(scalar(&mut session, "SELECT 1"), "1");
    assert_eq!(
        sqlstate(&session.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ", &[])),
        "25001"
    );
    session.execute("ROLLBACK", &[]).unwrap();
}

// ---------------------------------------------------------------------------
// D. 持久性：提交后的数据在重开/崩溃后可读，回滚不留痕迹
// ---------------------------------------------------------------------------

#[test]
fn durability_committed_transaction_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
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
        session
            .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
            .unwrap();
        session.execute("BEGIN", &[]).unwrap();
        for id in 1..=20 {
            session
                .execute(&format!("INSERT INTO t VALUES ({id}, 'v{id}')"), &[])
                .unwrap();
        }
        session.execute("COMMIT", &[]).unwrap();
    }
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
    assert_eq!(count(&mut session, "SELECT count(*) FROM t"), 20);
    assert_eq!(scalar(&mut session, "SELECT v FROM t WHERE id = 20"), "v20");
}

#[test]
fn durability_rollback_leaves_no_trace_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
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
        session
            .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
            .unwrap();
        session.execute("BEGIN", &[]).unwrap();
        session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
        session.execute("ROLLBACK", &[]).unwrap();
    }
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Sync,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    assert_eq!(count(&mut database.connect(), "SELECT count(*) FROM t"), 0);
}

#[test]
fn durability_synchronous_commit_off_still_reopens_cleanly() {
    // synchronous_commit=off 只降低落盘强度，不改可见性；进程正常退出后数据仍可读。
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
            .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
            .unwrap();
        session
            .execute("SET synchronous_commit = off", &[])
            .unwrap();
        session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
        database.flush().unwrap();
    }
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    assert_eq!(count(&mut database.connect(), "SELECT count(*) FROM t"), 1);
}
