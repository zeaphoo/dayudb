//! M6b：变更日志（CDC）与 PITR 重放。

use std::path::Path;

use dayudb::{Database, QueryResult};

fn open(path: &Path) -> Database {
    Database::open(path).unwrap()
}

fn exec(db: &Database, sql: &str) -> QueryResult {
    db.connect()
        .execute(sql, &[])
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

fn format(result: &QueryResult) -> Vec<Vec<String>> {
    result
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn change_log_records_writes() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)");
    let baseline = dayudb::current_csn(&db).unwrap();
    exec(&db, "INSERT INTO t VALUES (1, 'a')");
    exec(&db, "UPDATE t SET name = 'b' WHERE id = 1");
    exec(&db, "DELETE FROM t WHERE id = 1");

    let entries = dayudb::changes(&db, baseline, 1000).unwrap();
    assert!(!entries.is_empty());
    assert!(entries.iter().all(|entry| entry.csn > baseline));
    // CSN 单调不降。
    let mut last = 0;
    for entry in &entries {
        assert!(entry.csn >= last);
        last = entry.csn;
    }
    // 至少能看到行 key 的写入与删除。
    assert!(entries
        .iter()
        .any(|entry| entry.key.windows(4).any(|w| w == b"/id/")));
}

#[test]
fn pitr_replays_changes_onto_physical_base() {
    let source_dir = tempfile::tempdir().unwrap();
    let base_dir = tempfile::tempdir().unwrap();

    // 1) 基线：建表 + 插入一行，记录 CSN 后做一次「物理备份」（目录拷贝）。
    let base_csn = {
        let db = open(source_dir.path());
        exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)");
        exec(&db, "INSERT INTO t VALUES (1, 'base')");
        let csn = dayudb::current_csn(&db).unwrap();
        db.flush().unwrap();
        drop(db);
        copy_dir(source_dir.path(), base_dir.path());
        csn
    };

    // 2) 基线之后继续写入。
    let source = open(source_dir.path());
    exec(&source, "INSERT INTO t VALUES (2, 'after')");
    exec(&source, "UPDATE t SET name = 'changed' WHERE id = 1");
    let entries = dayudb::changes(&source, base_csn, 10000).unwrap();
    assert!(!entries.is_empty());

    // 3) 把日志重放到物理基线上。
    let target = open(base_dir.path());
    assert_eq!(
        format(&exec(&target, "SELECT id, name FROM t ORDER BY id")),
        vec![vec!["1".to_string(), "base".to_string()]]
    );
    dayudb::apply_changes(&target, &entries).unwrap();

    // 4) 重放后与源库一致。
    let source_rows = format(&exec(&source, "SELECT id, name FROM t ORDER BY id"));
    let target_rows = format(&exec(&target, "SELECT id, name FROM t ORDER BY id"));
    assert_eq!(target_rows, source_rows);
    assert_eq!(
        target_rows,
        vec![
            vec!["1".to_string(), "changed".to_string()],
            vec!["2".to_string(), "after".to_string()],
        ]
    );
}

#[test]
fn pitr_can_stop_at_a_target_csn() {
    let source_dir = tempfile::tempdir().unwrap();
    let base_dir = tempfile::tempdir().unwrap();

    let db = open(source_dir.path());
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    let base_csn = dayudb::current_csn(&db).unwrap();
    db.flush().unwrap();
    drop(db);
    copy_dir(source_dir.path(), base_dir.path());

    let source = open(source_dir.path());
    exec(&source, "INSERT INTO t VALUES (1)");
    let first_csn = dayudb::current_csn(&source).unwrap();
    exec(&source, "INSERT INTO t VALUES (2)");

    let entries = dayudb::changes(&source, base_csn, 10000).unwrap();
    let partial: Vec<_> = entries
        .iter()
        .filter(|entry| entry.csn <= first_csn)
        .cloned()
        .collect();
    assert!(!partial.is_empty());

    let target = open(base_dir.path());
    dayudb::apply_changes(&target, &partial).unwrap();
    assert_eq!(
        format(&exec(&target, "SELECT id FROM t ORDER BY id")),
        vec![vec!["1".to_string()]]
    );
}
