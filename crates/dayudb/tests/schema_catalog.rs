//! Catalog 视图反映真实 schema。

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
fn pg_namespace_lists_created_schemas() {
    let mut session = session();
    session.execute("CREATE SCHEMA sp", &[]).unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT count(*) FROM pg_namespace WHERE nspname = 'sp'"
        ),
        "1"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT count(*) FROM information_schema.schemata WHERE schema_name = 'sp'"
        ),
        "1"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT nspname FROM pg_namespace WHERE oid = 2200"
        ),
        "public"
    );
}

#[test]
fn pg_class_splits_schema_and_relname() {
    let mut session = session();
    session.execute("CREATE SCHEMA sp", &[]).unwrap();
    session
        .execute("CREATE TABLE sp.t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    let schema_oid = text(
        &mut session,
        "SELECT oid FROM pg_namespace WHERE nspname = 'sp'",
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT relnamespace FROM pg_class WHERE relname = 't'"
        ),
        schema_oid
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT count(*) FROM pg_class WHERE relname = 'sp.t'"
        ),
        "0"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT schemaname FROM pg_tables WHERE tablename = 't'"
        ),
        "sp"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT table_schema FROM information_schema.tables WHERE table_name = 't'"
        ),
        "sp"
    );
}

#[test]
fn public_objects_are_in_public_namespace() {
    let mut session = session();
    session
        .execute("CREATE TABLE public.t (id BIGINT)", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT relnamespace FROM pg_class WHERE relname = 't'"
        ),
        "2200"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT schemaname FROM pg_tables WHERE tablename = 't'"
        ),
        "public"
    );
}
