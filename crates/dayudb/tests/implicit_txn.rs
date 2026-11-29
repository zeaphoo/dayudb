//! 隐式事务块的不变量：服务端在查询单元边界上开启、提交或回滚。

use std::sync::Arc;

use dayudb::{Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn setup() -> Session {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
}

fn count(session: &mut Session) -> i64 {
    let result = session.query("SELECT count(*) FROM t", &[]).unwrap();
    match &result.rows[0][0] {
        Value::BigInt(value) => *value,
        other => panic!("unexpected count value: {other:?}"),
    }
}

#[test]
fn implicit_block_commits_all_writes() {
    let mut session = setup();
    session.begin_implicit().unwrap();
    assert_eq!(session.transaction_status(), b'I');
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (2)", &[]).unwrap();
    session.commit_implicit().unwrap();
    assert_eq!(session.transaction_status(), b'I');
    assert_eq!(count(&mut session), 2);
}

#[test]
fn implicit_block_rolls_back_all_writes() {
    let mut session = setup();
    session.begin_implicit().unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.rollback_implicit();
    assert_eq!(session.transaction_status(), b'I');
    assert_eq!(count(&mut session), 0);
}

#[test]
fn begin_upgrades_implicit_transaction() {
    let mut session = setup();
    session.begin_implicit().unwrap();
    session.execute("BEGIN", &[]).unwrap();
    assert_eq!(session.transaction_status(), b'T');
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.execute("COMMIT", &[]).unwrap();
    assert_eq!(session.transaction_status(), b'I');
    // 隐式事务已被 COMMIT 结束，commit_implicit 必须是空操作。
    session.commit_implicit().unwrap();
    assert_eq!(count(&mut session), 1);
}

#[test]
fn implicit_is_noop_inside_explicit_transaction() {
    let mut session = setup();
    session.execute("BEGIN", &[]).unwrap();
    session.begin_implicit().unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    // 显式事务内的失败进入 aborted，而不是被隐式回滚。
    assert!(session.execute("INSERT INTO t VALUES (1)", &[]).is_err());
    assert_eq!(session.transaction_status(), b'E');
    let error = session.execute("SELECT 1", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "25P02");
    session.execute("ROLLBACK", &[]).unwrap();
    assert_eq!(session.transaction_status(), b'I');
    assert_eq!(count(&mut session), 0);
}

#[test]
fn implicit_failure_does_not_poison_session() {
    let mut session = setup();
    session.begin_implicit().unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    assert!(session.execute("INSERT INTO t VALUES (1)", &[]).is_err());
    session.rollback_implicit();
    assert_eq!(session.transaction_status(), b'I');
    session.execute("INSERT INTO t VALUES (2)", &[]).unwrap();
    assert_eq!(count(&mut session), 1);
}

#[test]
fn commit_implicit_without_begin_is_noop() {
    let mut session = setup();
    session.commit_implicit().unwrap();
    session.rollback_implicit();
    assert_eq!(session.transaction_status(), b'I');
    assert_eq!(count(&mut session), 0);
}
