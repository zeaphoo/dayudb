//! schema 限定符：`main`/`public` 等价，其他前缀报错，目录 schema 只读。

use dayudb::{AuditMode, Database, Durability, Options};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Buffered,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    (dir, database)
}

#[test]
fn public_and_main_are_the_same_schema() {
    let (_dir, database) = open();
    let mut session = database.connect();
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
        .execute("INSERT INTO public.t VALUES (2, 'b')", &[])
        .unwrap();

    let main = session.execute("SELECT count(*) FROM main.t", &[]).unwrap();
    let public = session
        .execute("SELECT count(*) FROM public.t", &[])
        .unwrap();
    assert_eq!(main.rows[0][0].format(), "2");
    assert_eq!(public.rows[0][0].format(), "2");

    session
        .execute("DELETE FROM main.t WHERE id = 2", &[])
        .unwrap();
    let remaining = session
        .execute("SELECT count(*) FROM public.t", &[])
        .unwrap();
    assert_eq!(remaining.rows[0][0].format(), "1");
    session.execute("DROP TABLE public.t", &[]).unwrap();
}

#[test]
fn unknown_schema_does_not_fall_back_to_main() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();

    let error = session.execute("SELECT * FROM other.t", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
    let error = session
        .execute("INSERT INTO other.t VALUES (2)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
    let error = session
        .execute("UPDATE other.t SET id = 3", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
    let error = session.execute("DELETE FROM other.t", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
    let error = session
        .execute("CREATE TABLE other.t2 (id BIGINT PRIMARY KEY)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
    assert_eq!(
        session.execute("SELECT count(*) FROM t", &[]).unwrap().rows[0][0].format(),
        "1"
    );
}

#[test]
fn three_part_names_are_rejected() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let error = session
        .execute("SELECT * FROM main.public.t", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
    let error = session
        .execute("CREATE TABLE main.public.t (id BIGINT PRIMARY KEY)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
}

#[test]
fn catalog_views_accept_qualified_names() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();

    let bare = session
        .execute("SELECT count(*) FROM pg_class", &[])
        .unwrap();
    let qualified = session
        .execute("SELECT count(*) FROM pg_catalog.pg_class", &[])
        .unwrap();
    assert_eq!(bare.rows[0][0].format(), qualified.rows[0][0].format());

    let qualified = session
        .execute("SELECT table_name FROM info_schema.tables WHERE 1 = 0", &[])
        .unwrap_err();
    assert_eq!(qualified.sqlstate(), "3F000");

    let qualified = session
        .execute(
            "SELECT table_name FROM information_schema.tables WHERE table_name = 't'",
            &[],
        )
        .unwrap();
    assert_eq!(qualified.rows.len(), 1);
}

#[test]
fn catalog_schemas_are_read_only() {
    let (_dir, database) = open();
    let mut session = database.connect();
    let error = session
        .execute("CREATE TABLE pg_catalog.t (id BIGINT PRIMARY KEY)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42501");
    let error = session
        .execute("INSERT INTO pg_catalog.pg_class VALUES (1)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42501");
    let error = session
        .execute("DROP TABLE information_schema.tables", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42501");
}

#[test]
fn qualified_index_sequence_view_and_type() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE public.t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session.execute("CREATE SEQUENCE public.s", &[]).unwrap();
    session
        .execute("CREATE INDEX public.i ON public.t (id)", &[])
        .unwrap();
    session
        .execute("CREATE VIEW public.v AS SELECT id FROM public.t", &[])
        .unwrap();
    session
        .execute("CREATE TYPE public.mood AS ENUM ('ok', 'bad')", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE public.typed (id BIGINT PRIMARY KEY, state public.mood)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO public.typed VALUES (1, 'ok')", &[])
        .unwrap();

    assert_eq!(
        session
            .execute("SELECT count(*) FROM main.v", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "0"
    );
    session.execute("DROP INDEX public.i", &[]).unwrap();
    session.execute("DROP SEQUENCE public.s", &[]).unwrap();
    session.execute("DROP VIEW public.v", &[]).unwrap();
    session.execute("DROP TABLE public.typed", &[]).unwrap();
}

#[test]
fn alias_and_qualified_column() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE public.t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute("INSERT INTO public.t VALUES (7)", &[])
        .unwrap();
    let result = session
        .execute("SELECT x.id FROM public.t AS x", &[])
        .unwrap();
    assert_eq!(result.columns[0].name, "id");
    assert_eq!(result.rows[0][0].format(), "7");
}
