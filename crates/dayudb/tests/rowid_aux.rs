//! 无主键表：备份/恢复、CDC、ON CONFLICT/MERGE 与辅助路径。

use std::path::Path;

use dayudb::{AuditMode, Database, Durability, Options};

fn open(path: &Path) -> Database {
    Database::open_with(
        path,
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap()
}

fn fresh() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let database = open(dir.path());
    (dir, database)
}

fn rows(database: &Database, sql: &str) -> Vec<Vec<String>> {
    database
        .connect()
        .execute(sql, &[])
        .unwrap()
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn count(database: &Database, table: &str) -> String {
    rows(database, &format!("SELECT count(*) FROM {table}"))[0][0].clone()
}

#[test]
fn logical_dump_restore_reallocates_rowid() {
    let (_dir, database) = fresh();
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
    session
        .execute("CREATE UNIQUE INDEX logs_at ON logs (at)", &[])
        .unwrap();
    let sql = dayudb::dump(&database).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let target = open(dir.path());
    dayudb::restore(&target, &sql).unwrap();
    assert_eq!(count(&target, "logs"), "3");
    assert_eq!(
        rows(&target, "SELECT msg FROM logs ORDER BY at"),
        vec![
            vec!["a".to_string()],
            vec!["b".to_string()],
            vec!["c".to_string()],
        ]
    );

    // 恢复后的 rowid 计数器从 0 重新分配，不能与已恢复的行冲突。
    target
        .connect()
        .execute("INSERT INTO logs VALUES ('t4', 'd')", &[])
        .unwrap();
    assert_eq!(count(&target, "logs"), "4");
    assert_eq!(
        rows(&target, "SELECT msg FROM logs WHERE at = 't4'"),
        vec![vec!["d".to_string()]]
    );
    let conflict = target
        .connect()
        .execute("INSERT INTO logs VALUES ('t4', 'dup')", &[])
        .unwrap_err();
    assert_eq!(conflict.sqlstate(), "23505");
}

#[test]
fn physical_snapshot_keeps_rowid_counter() {
    let (dir, database) = fresh();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE events (v BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO events VALUES (1), (2), (3)", &[])
        .unwrap();
    let snapshot = dir.path().join("snap.bin");
    dayudb::physical_backup(&database, &snapshot).unwrap();

    let target_dir = tempfile::tempdir().unwrap();
    let target_path = target_dir.path().join("restored");
    dayudb::physical_restore(&target_path, &snapshot).unwrap();
    let target = open(&target_path);
    assert_eq!(count(&target, "events"), "3");

    // 计数器随快照恢复；重新分配的 rowid 必须继续向后，不能覆盖已有行。
    target
        .connect()
        .execute("INSERT INTO events VALUES (4)", &[])
        .unwrap();
    assert_eq!(count(&target, "events"), "4");
    assert_eq!(
        rows(&target, "SELECT v FROM events ORDER BY v"),
        vec![
            vec!["1".to_string()],
            vec!["2".to_string()],
            vec!["3".to_string()],
            vec!["4".to_string()],
        ]
    );
}

#[test]
fn cdc_replay_no_pk_table() {
    let (dir, database) = fresh();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE logs (msg TEXT)", &[])
        .unwrap();
    let base = dayudb::current_csn(&database).unwrap();
    let snapshot = dir.path().join("base.bin");
    dayudb::physical_backup(&database, &snapshot).unwrap();

    session
        .execute("INSERT INTO logs VALUES ('a'), ('b')", &[])
        .unwrap();
    let to = dayudb::current_csn(&database).unwrap();
    let changes = dir.path().join("changes.bin");
    dayudb::export_changes(&database, &changes, base, to).unwrap();

    let target_dir = tempfile::tempdir().unwrap();
    let target_path = target_dir.path().join("restored");
    dayudb::physical_restore(&target_path, &snapshot).unwrap();
    let target = open(&target_path);
    let replayed = dayudb::replay_changes(&target, &changes, to).unwrap();
    assert!(replayed > 0);
    assert_eq!(count(&target, "logs"), "2");

    // 重放包含 rowid 计数器，后续插入从重放后的位置继续。
    target
        .connect()
        .execute("INSERT INTO logs VALUES ('c')", &[])
        .unwrap();
    assert_eq!(count(&target, "logs"), "3");
    assert_eq!(
        rows(&target, "SELECT msg FROM logs ORDER BY msg"),
        vec![
            vec!["a".to_string()],
            vec!["b".to_string()],
            vec!["c".to_string()],
        ]
    );
}

#[test]
fn on_conflict_on_unique_index_without_primary_key() {
    let (_dir, database) = fresh();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE q (v BIGINT, s TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE UNIQUE INDEX q_v ON q (v)", &[])
        .unwrap();
    session
        .execute("INSERT INTO q VALUES (1, 'a')", &[])
        .unwrap();
    let result = session
        .execute("INSERT INTO q VALUES (1, 'b') ON CONFLICT DO NOTHING", &[])
        .unwrap();
    assert_eq!(result.affected, 0);
    assert_eq!(count(&database, "q"), "1");

    session
        .execute(
            "INSERT INTO q VALUES (1, 'c') ON CONFLICT (v) DO UPDATE SET s = excluded.s",
            &[],
        )
        .unwrap();
    assert_eq!(
        rows(&database, "SELECT s FROM q WHERE v = 1"),
        vec![vec!["c".to_string()]]
    );
    assert_eq!(count(&database, "q"), "1");

    session
        .execute(
            "INSERT INTO q VALUES (2, 'd') ON CONFLICT (v) DO UPDATE SET s = excluded.s",
            &[],
        )
        .unwrap();
    assert_eq!(count(&database, "q"), "2");
}

#[test]
fn merge_without_primary_key() {
    let (_dir, database) = fresh();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE target (v BIGINT, amount BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO target VALUES (1, 10), (2, 20)", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE source (v BIGINT PRIMARY KEY, amount BIGINT)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO source VALUES (2, 200), (3, 300)", &[])
        .unwrap();
    let result = session
        .execute(
            "MERGE INTO target t USING source s ON t.v = s.v
             WHEN MATCHED THEN UPDATE SET amount = s.amount
             WHEN NOT MATCHED THEN INSERT (v, amount) VALUES (s.v, s.amount)",
            &[],
        )
        .unwrap();
    assert_eq!(result.affected, 2);
    assert_eq!(
        rows(&database, "SELECT v, amount FROM target ORDER BY v"),
        vec![
            vec!["1".to_string(), "10".to_string()],
            vec!["2".to_string(), "200".to_string()],
            vec!["3".to_string(), "300".to_string()],
        ]
    );
}

#[test]
fn rowid_is_not_exposed_and_triggers_see_new_row() {
    let (_dir, database) = fresh();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE logs (msg TEXT, n BIGINT)", &[])
        .unwrap();
    session
        .execute("CREATE TABLE audit (msg TEXT)", &[])
        .unwrap();
    session
        .execute(
            "CREATE FUNCTION logs_trg() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
                 INSERT INTO audit VALUES (NEW.msg);
                 RETURN NEW;
             END;
             $$",
            &[],
        )
        .unwrap();
    session
        .execute(
            "CREATE TRIGGER logs_audit AFTER INSERT ON logs
             FOR EACH ROW EXECUTE FUNCTION logs_trg()",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO logs VALUES ('a', 1), ('b', 2)", &[])
        .unwrap();
    assert_eq!(count(&database, "audit"), "2");

    let star = session.execute("SELECT * FROM logs", &[]).unwrap();
    assert_eq!(star.columns.len(), 2);
    assert!(star.columns.iter().all(|column| column.name != "rowid"));
    let qualified = session.execute("SELECT l.* FROM logs l", &[]).unwrap();
    assert_eq!(qualified.columns.len(), 2);
    assert!(qualified
        .columns
        .iter()
        .all(|column| column.name != "rowid"));
    let returned = session
        .execute("INSERT INTO logs VALUES ('c', 3) RETURNING *", &[])
        .unwrap();
    assert_eq!(returned.columns.len(), 2);
    assert!(returned.columns.iter().all(|column| column.name != "rowid"));

    session
        .execute("CREATE VIEW log_view AS SELECT msg FROM logs", &[])
        .unwrap();
    assert_eq!(count(&database, "log_view"), "3");
    assert_eq!(
        session
            .execute("SELECT * FROM log_view", &[])
            .unwrap()
            .columns
            .len(),
        1
    );

    let plan = session
        .execute("EXPLAIN SELECT * FROM logs", &[])
        .unwrap()
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!plan.contains("rowid"), "{plan}");
}

#[test]
fn row_level_security_on_no_pk_table() {
    let (_dir, database) = fresh();
    database
        .connect()
        .execute("CREATE ROLE alice LOGIN", &[])
        .unwrap();
    let mut admin = database.connect();
    admin
        .execute(
            "CREATE TABLE owned (tenant_id BIGINT, name TEXT)",
            &[],
        )
        .unwrap();
    admin
        .execute(
            "INSERT INTO owned VALUES (1, 'a'), (2, 'b')",
            &[],
        )
        .unwrap();
    admin
        .execute("GRANT SELECT ON owned TO alice", &[])
        .unwrap();
    admin
        .execute("ALTER TABLE owned ENABLE ROW LEVEL SECURITY", &[])
        .unwrap();
    admin
        .execute(
            "CREATE POLICY owned_policy ON owned USING (tenant_id = 1)",
            &[],
        )
        .unwrap();

    let visible = database
        .connect_as("alice")
        .execute("SELECT name FROM owned", &[])
        .unwrap();
    assert_eq!(visible.rows.len(), 1);
    assert_eq!(visible.rows[0][0].format(), "a");
}
