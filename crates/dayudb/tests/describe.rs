//! `Describe` 只做列推断，不执行语句。

use std::sync::Arc;

use dayudb::{ColumnType, Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

#[test]
fn describe_select_columns() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();

    let columns = session
        .describe("SELECT id, name FROM t WHERE id = $1", &[])
        .unwrap()
        .expect("SELECT should have columns");
    assert_eq!(columns.len(), 2);
    assert_eq!(columns[0].name, "id");
    assert_eq!(columns[0].ty, ColumnType::BigInt);
    assert_eq!(columns[1].name, "name");
    assert_eq!(columns[1].ty, ColumnType::Text);
}

#[test]
fn describe_star_and_join_using() {
    let mut session = session();
    session
        .execute("CREATE TABLE a (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE TABLE b (id BIGINT PRIMARY KEY, value TEXT)", &[])
        .unwrap();

    let columns = session
        .describe("SELECT * FROM a JOIN b USING (id)", &[])
        .unwrap()
        .expect("join should have columns");
    let names: Vec<&str> = columns.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "value"]);
}

#[test]
fn describe_aggregate_columns() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();

    let columns = session
        .describe("SELECT name, count(*) FROM t GROUP BY name", &[])
        .unwrap()
        .expect("aggregate should have columns");
    assert_eq!(columns.len(), 2);
    assert_eq!(columns[0].name, "name");
    assert_eq!(columns[1].ty, ColumnType::BigInt);
}

#[test]
fn describe_returning_columns() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();

    let columns = session
        .describe(
            "INSERT INTO t (id, name) VALUES (1, 'x') RETURNING id, name",
            &[],
        )
        .unwrap()
        .expect("RETURNING should have columns");
    assert_eq!(columns.len(), 2);
    assert_eq!(columns[0].name, "id");
    assert_eq!(columns[0].ty, ColumnType::BigInt);
    assert_eq!(columns[1].name, "name");
    assert_eq!(columns[1].ty, ColumnType::Text);

    assert!(session
        .describe("INSERT INTO t (id) VALUES (1)", &[])
        .unwrap()
        .is_none());
}

#[test]
fn describe_does_not_execute() {
    let mut session = session();
    session.execute("CREATE SEQUENCE s", &[]).unwrap();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY DEFAULT nextval('s'))",
            &[],
        )
        .unwrap();

    // Describe 不应推进序列。
    session
        .describe("INSERT INTO t (id) VALUES (nextval('s'))", &[])
        .unwrap();
    session.describe("SELECT nextval('s')", &[]).unwrap();

    let result = session.query("SELECT nextval('s')", &[]).unwrap();
    assert_eq!(result.rows[0][0], Value::BigInt(1));
}

#[test]
fn describe_carries_declared_types() {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE typed (id BIGINT PRIMARY KEY, s SMALLINT, v VARCHAR(5), n NUMERIC(10,2))",
            &[],
        )
        .unwrap();
    let columns = session
        .describe("SELECT s, v, n, CAST(id AS VARCHAR(3)) FROM typed", &[])
        .unwrap()
        .unwrap();
    assert_eq!(columns[0].declared.name.as_deref(), Some("int2"));
    assert_eq!(columns[0].declared.modifier, -1);
    assert_eq!(columns[1].declared.name.as_deref(), Some("varchar"));
    assert_eq!(columns[1].declared.modifier, 9);
    assert_eq!(columns[2].declared.name.as_deref(), Some("numeric"));
    assert_eq!(columns[2].declared.modifier, 655_366);
    assert_eq!(columns[3].declared.name.as_deref(), Some("varchar"));
    assert_eq!(columns[3].declared.modifier, 7);
}
