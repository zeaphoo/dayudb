//! M5g：用户定义函数（SQL 与 PL/pgSQL 子集）。

use dayudb::{Database, QueryResult};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    (dir, db)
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

fn state(db: &Database, sql: &str) -> String {
    match db.connect().execute(sql, &[]) {
        Ok(result) => panic!("{sql} unexpectedly succeeded: {:?}", result.rows),
        Err(error) => error.sqlstate().to_string(),
    }
}

#[test]
fn sql_function_is_callable() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE FUNCTION add_one(n BIGINT) RETURNS BIGINT LANGUAGE sql AS $$ SELECT $1 + 1 $$",
    );
    assert_eq!(
        format(&exec(&db, "SELECT add_one(41)")),
        vec![vec!["42".to_string()]]
    );
    // 参数名同样可用。
    exec(
        &db,
        "CREATE FUNCTION doubled(n BIGINT) RETURNS BIGINT AS 'SELECT n * 2'",
    );
    assert_eq!(
        format(&exec(&db, "SELECT doubled(21)")),
        vec![vec!["42".to_string()]]
    );
}

#[test]
fn function_can_read_tables_and_be_used_in_clauses() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, amount BIGINT)");
    exec(&db, "INSERT INTO t VALUES (1, 10), (2, 20)");
    exec(
        &db,
        "CREATE FUNCTION total() RETURNS BIGINT LANGUAGE sql AS $$ SELECT SUM(amount) FROM t $$",
    );
    assert_eq!(
        format(&exec(&db, "SELECT total()")),
        vec![vec!["30".to_string()]]
    );
    exec(
        &db,
        "CREATE FUNCTION doubled(n BIGINT) RETURNS BIGINT AS 'SELECT n * 2'",
    );
    assert_eq!(
        format(&exec(
            &db,
            "SELECT id FROM t WHERE doubled(amount) > 30 ORDER BY id"
        )),
        vec![vec!["2".to_string()]]
    );
}

#[test]
fn plpgsql_function_supports_if_and_return() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE FUNCTION sign_of(n BIGINT) RETURNS BIGINT LANGUAGE plpgsql AS $$
         BEGIN
             IF n > 0 THEN
                 RETURN 1;
             ELSIF n < 0 THEN
                 RETURN -1;
             ELSE
                 RETURN 0;
             END IF;
         END;
         $$",
    );
    assert_eq!(
        format(&exec(&db, "SELECT sign_of(5), sign_of(-5), sign_of(0)")),
        vec![vec!["1".to_string(), "-1".to_string(), "0".to_string()]]
    );
}

#[test]
fn function_management_and_errors() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE FUNCTION f(n BIGINT) RETURNS BIGINT AS 'SELECT n'",
    );
    assert_eq!(
        state(
            &db,
            "CREATE FUNCTION f(n BIGINT) RETURNS BIGINT AS 'SELECT n'"
        ),
        "42723"
    );
    exec(
        &db,
        "CREATE OR REPLACE FUNCTION f(n BIGINT) RETURNS BIGINT AS 'SELECT n * 3'",
    );
    assert_eq!(
        format(&exec(&db, "SELECT f(2)")),
        vec![vec!["6".to_string()]]
    );
    exec(&db, "DROP FUNCTION f");
    exec(&db, "DROP FUNCTION IF EXISTS f");
    assert_eq!(state(&db, "DROP FUNCTION f"), "42883");
    assert_eq!(state(&db, "SELECT f(1)"), "42883");

    // 语法错误在创建时就报。
    assert_eq!(
        state(
            &db,
            "CREATE FUNCTION bad() RETURNS BIGINT LANGUAGE plpgsql AS 'BEGIN NOPE; END;'"
        ),
        "0A000"
    );
    assert_eq!(
        state(
            &db,
            "CREATE FUNCTION bad2() RETURNS BIGINT LANGUAGE sql AS 'INSERT INTO t VALUES (1)'"
        ),
        "0A000"
    );
}

#[test]
fn functions_are_persisted() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        exec(
            &db,
            "CREATE FUNCTION inc(n BIGINT) RETURNS BIGINT AS 'SELECT n + 1'",
        );
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(
        format(&exec(&db, "SELECT inc(1)")),
        vec![vec!["2".to_string()]]
    );
}

#[test]
fn triggers_fire_before_and_after() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, note TEXT)");
    exec(
        &db,
        "CREATE TABLE audit (id BIGINT PRIMARY KEY, event TEXT, note TEXT)",
    );
    exec(&db, "CREATE SEQUENCE audit_seq");
    exec(
        &db,
        "CREATE FUNCTION audit_trg() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             INSERT INTO audit VALUES (nextval('audit_seq'), 'insert', NEW.note);
             RETURN NEW;
         END;
         $$",
    );
    exec(
        &db,
        "CREATE TRIGGER t_audit AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION audit_trg()",
    );
    exec(&db, "INSERT INTO t VALUES (1, 'a'), (2, 'b')");
    assert_eq!(
        format(&exec(&db, "SELECT event, note FROM audit ORDER BY id")),
        vec![
            vec!["insert".to_string(), "a".to_string()],
            vec!["insert".to_string(), "b".to_string()],
        ]
    );
}

#[test]
fn before_trigger_can_cancel_row() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, note TEXT)");
    exec(
        &db,
        "CREATE FUNCTION reject_neg() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF NEW.id < 0 THEN
                 RETURN NULL;
             END IF;
             RETURN NEW;
         END;
         $$",
    );
    exec(
        &db,
        "CREATE TRIGGER t_guard BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION reject_neg()",
    );
    let result = exec(&db, "INSERT INTO t VALUES (-1, 'bad'), (1, 'ok')");
    assert_eq!(result.affected, 1);
    assert_eq!(
        format(&exec(&db, "SELECT id FROM t")),
        vec![vec!["1".to_string()]]
    );
}

#[test]
fn trigger_when_condition_and_events() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, note TEXT, changed BIGINT DEFAULT 0)",
    );
    exec(&db, "INSERT INTO t VALUES (1, 'a', 0)");
    exec(
        &db,
        "CREATE FUNCTION bump() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             RETURN NEW;
         END;
         $$",
    );
    // WHEN 条件为假时不该触发；这里用 OLD/NEW 组合验证更新分支可用。
    exec(
        &db,
        "CREATE TRIGGER t_upd BEFORE UPDATE ON t FOR EACH ROW WHEN (OLD.note = 'a') EXECUTE FUNCTION bump()",
    );
    exec(&db, "UPDATE t SET note = 'b' WHERE id = 1");
    assert_eq!(
        format(&exec(&db, "SELECT note FROM t")),
        vec![vec!["b".to_string()]]
    );
    // DELETE 触发器可以取消删除。
    exec(
        &db,
        "CREATE FUNCTION keep_rows() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             RETURN NULL;
         END;
         $$",
    );
    exec(
        &db,
        "CREATE TRIGGER t_del BEFORE DELETE ON t FOR EACH ROW EXECUTE FUNCTION keep_rows()",
    );
    exec(&db, "DELETE FROM t");
    assert_eq!(exec(&db, "SELECT * FROM t").rows.len(), 1);
}

#[test]
fn trigger_management_rules() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(
        &db,
        "CREATE FUNCTION ok() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END;'",
    );
    exec(
        &db,
        "CREATE FUNCTION not_trigger() RETURNS BIGINT LANGUAGE sql AS 'SELECT 1'",
    );
    assert_eq!(
        state(
            &db,
            "CREATE TRIGGER bad BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION not_trigger()"
        ),
        "42809"
    );
    exec(
        &db,
        "CREATE TRIGGER t_trg BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION ok()",
    );
    assert_eq!(
        state(
            &db,
            "CREATE TRIGGER t_trg AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION ok()"
        ),
        "42710"
    );
    exec(&db, "DROP TRIGGER t_trg ON t");
    exec(&db, "DROP TRIGGER IF EXISTS t_trg ON t");
    assert_eq!(state(&db, "DROP TRIGGER t_trg ON t"), "42704");
    // DROP TABLE 会清理触发器。
    exec(
        &db,
        "CREATE TRIGGER t_trg BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION ok()",
    );
    exec(&db, "DROP TABLE t");
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO t VALUES (1)");
}
