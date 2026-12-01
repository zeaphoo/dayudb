//! `search_path` 解析：public/main 别名、顺序、`$user`、空路径。

use std::sync::Arc;

use dayudb::Session;
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn text(session: &mut Session, sql: &str) -> String {
    session.query(sql, &[]).unwrap().rows[0][0].format()
}

fn show(session: &mut Session, name: &str) -> String {
    session.execute(&format!("SHOW {name}"), &[]).unwrap().rows[0][0].format()
}

#[test]
fn public_main_and_bare_names_are_one_object() {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE public.t (id BIGINT PRIMARY KEY, name TEXT)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO main.t VALUES (1, 'a')", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (2, 'b')", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM public.t"), "2");
    assert_eq!(text(&mut session, "SELECT count(*) FROM main.t"), "2");
    assert_eq!(text(&mut session, "SELECT count(*) FROM t"), "2");
    let error = session
        .execute("CREATE TABLE public.t (id BIGINT PRIMARY KEY)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42P07");
    session.execute("DROP TABLE main.t", &[]).unwrap();
}

#[test]
fn search_path_order_and_missing_schema() {
    let mut session = session();
    session.execute("CREATE SCHEMA s1", &[]).unwrap();
    session.execute("CREATE SCHEMA s2", &[]).unwrap();
    session.execute("SET search_path = s1, s2", &[]).unwrap();
    session.execute("CREATE TABLE t (id BIGINT)", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.execute("SET search_path = s2, s1", &[]).unwrap();
    session.execute("CREATE TABLE t (id BIGINT)", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (2)", &[]).unwrap();

    session.execute("SET search_path = s1, s2", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT id FROM t"), "1");
    session.execute("SET search_path = s2, s1", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT id FROM t"), "2");

    // 不存在的 schema 在 SET 时被接受，解析时跳过。
    session
        .execute("SET search_path = missing, s1, s2", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT id FROM t"), "1");
    assert_eq!(show(&mut session, "search_path"), "missing, s1, s2");
    assert_eq!(
        text(&mut session, "SELECT current_schemas(false)"),
        "{s1,s2}"
    );
    session.execute("CREATE SCHEMA s3", &[]).unwrap();
    session
        .execute("SET search_path = missing, s3", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT current_schemas(false)"), "{s3}");
}

#[test]
fn dollar_user_is_expanded() {
    let mut session = session();
    session.execute("CREATE SCHEMA dayudb", &[]).unwrap();
    session
        .execute("SET search_path = \"$user\", public", &[])
        .unwrap();
    session.execute("CREATE TABLE t (id BIGINT)", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (7)", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT current_schema"), "dayudb");
    assert_eq!(text(&mut session, "SELECT id FROM dayudb.t"), "7");
    assert_eq!(
        session
            .execute("SELECT * FROM public.t", &[])
            .unwrap_err()
            .sqlstate(),
        "42P01"
    );
}

#[test]
fn public_must_be_in_path_for_bare_names() {
    let mut session = session();
    session.execute("CREATE SCHEMA s1", &[]).unwrap();
    session.execute("CREATE TABLE t (id BIGINT)", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    session.execute("SET search_path = s1", &[]).unwrap();
    assert_eq!(
        session
            .execute("SELECT * FROM t", &[])
            .unwrap_err()
            .sqlstate(),
        "42P01"
    );
    session
        .execute("SET search_path = public, s1", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT id FROM t"), "1");
}

#[test]
fn empty_search_path_has_no_write_target() {
    let mut session = session();
    session.execute("SET search_path = ''", &[]).unwrap();
    assert_eq!(show(&mut session, "search_path"), "");
    assert!(session.query("SELECT current_schema", &[]).unwrap().rows[0][0].is_null());
    let error = session
        .execute("CREATE TABLE t (id BIGINT)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
    let error = session.execute("SELECT * FROM t", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42P01");
}

#[test]
fn default_search_path_is_pg_style() {
    let mut session = session();
    let value = show(&mut session, "search_path");
    assert!(value.contains("public"), "{value}");
    assert_eq!(text(&mut session, "SELECT current_schema"), "public");
    session.execute("CREATE TABLE t (id BIGINT)", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM t"), "0");
}

#[test]
fn explicit_unknown_schema_reports_schema_error() {
    let mut session = session();
    let error = session.execute("SELECT * FROM nope.t", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
    let error = session
        .execute("CREATE TABLE nope.t (id BIGINT)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
}
