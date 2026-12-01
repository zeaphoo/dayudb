//! 非空 `SET SCHEMA`、`CREATE SCHEMA AUTHORIZATION`、`DROP SCHEMA` 依赖。

use std::sync::Arc;

use dayudb::Session;
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn text(session: &mut Session, sql: &str) -> String {
    session.query(sql, &[]).unwrap().rows[0][0].format()
}

#[test]
fn set_schema_moves_non_empty_table() {
    let mut session = session();
    session.execute("CREATE SCHEMA a", &[]).unwrap();
    session.execute("CREATE SCHEMA b", &[]).unwrap();
    session
        .execute("CREATE TABLE a.t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE INDEX a.i ON a.t (name)", &[])
        .unwrap();
    session
        .execute("INSERT INTO a.t VALUES (1, 'one'), (2, 'two')", &[])
        .unwrap();
    session
        .execute("COMMENT ON TABLE a.t IS 'moved'", &[])
        .unwrap();
    session
        .execute("CREATE TABLE a.n (id BIGINT)", &[])
        .unwrap();
    session.execute("INSERT INTO a.n VALUES (5)", &[]).unwrap();

    session
        .execute("ALTER TABLE a.t SET SCHEMA b", &[])
        .unwrap();
    session
        .execute("ALTER TABLE a.n SET SCHEMA b", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.t"), "2");
    assert_eq!(
        text(&mut session, "SELECT id FROM b.t WHERE name = 'two'"),
        "2"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT schemaname FROM pg_tables WHERE tablename = 't'"
        ),
        "b"
    );
    assert_eq!(text(&mut session, "SELECT obj_description('b.t')"), "moved");
    session.execute("INSERT INTO b.n VALUES (6)", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.n"), "2");
    assert_eq!(
        session
            .execute("SELECT count(*) FROM a.t", &[])
            .unwrap_err()
            .sqlstate(),
        "42P01"
    );
}

#[test]
fn create_schema_authorization_and_permissions() {
    let mut session = session();
    session
        .execute("CREATE ROLE builder CREATEROLE", &[])
        .unwrap();
    session
        .execute("CREATE SCHEMA AUTHORIZATION builder", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT nspname FROM pg_namespace WHERE nspname = 'builder'"
        ),
        "builder"
    );
    session
        .execute("SET SESSION AUTHORIZATION builder", &[])
        .unwrap();
    session.execute("CREATE SCHEMA mine", &[]).unwrap();
    let error = session
        .execute("CREATE SCHEMA AUTHORIZATION dayudb", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42501");
    session
        .execute("SET SESSION AUTHORIZATION DEFAULT", &[])
        .unwrap();
}

#[test]
fn drop_schema_cascade_and_restrict() {
    let mut session = session();
    session.execute("CREATE SCHEMA a", &[]).unwrap();
    session
        .execute("CREATE TYPE a.mood AS ENUM ('ok')", &[])
        .unwrap();
    session
        .execute("CREATE FUNCTION a.f() RETURNS BIGINT RETURN 1", &[])
        .unwrap();
    session
        .execute("CREATE TABLE a.t (id BIGINT)", &[])
        .unwrap();
    session
        .execute("CREATE MATERIALIZED VIEW a.mv AS SELECT id FROM a.t", &[])
        .unwrap();
    let error = session.execute("DROP SCHEMA a", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "2BP01");
    session.execute("DROP SCHEMA a CASCADE", &[]).unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT count(*) FROM pg_namespace WHERE nspname = 'a'"
        ),
        "0"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT count(*) FROM pg_class WHERE relname = 'mv'"
        ),
        "0"
    );
    session.execute("CREATE SCHEMA a", &[]).unwrap();
}

#[test]
fn functions_resolve_through_search_path() {
    let mut session = session();
    session.execute("CREATE SCHEMA a", &[]).unwrap();
    session.execute("SET search_path = a", &[]).unwrap();
    session
        .execute("CREATE FUNCTION f() RETURNS BIGINT RETURN 42", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT f()"), "42");
    session.execute("DROP FUNCTION f()", &[]).unwrap();
    let error = session.execute("SELECT f()", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42883");
}
