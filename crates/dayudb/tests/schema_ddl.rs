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

#[test]
fn add_primary_key_rewrites_existing_rows() {
    let mut session = session();
    session
        .execute("CREATE TABLE apk (id BIGINT, name TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE INDEX apk_name ON apk (name)", &[])
        .unwrap();
    session
        .execute("INSERT INTO apk VALUES (1, 'one'), (2, 'two')", &[])
        .unwrap();
    session
        .execute("ALTER TABLE apk ADD PRIMARY KEY (id)", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT id FROM apk WHERE id = 2"), "2");
    assert_eq!(
        text(&mut session, "SELECT id FROM apk WHERE name = 'two'"),
        "2"
    );
    session
        .execute("UPDATE apk SET name = 'TWO' WHERE id = 2", &[])
        .unwrap();
    assert_eq!(
        text(&mut session, "SELECT name FROM apk WHERE id = 2"),
        "TWO"
    );
    let error = session
        .execute("INSERT INTO apk VALUES (2, 'dup')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
    let error = session
        .execute("INSERT INTO apk VALUES (NULL, 'null')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23502");
}

#[test]
fn add_primary_key_rejects_duplicates_and_nulls() {
    let mut session = session();
    session
        .execute("CREATE TABLE dup (id BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO dup VALUES (1), (1)", &[])
        .unwrap();
    let error = session
        .execute("ALTER TABLE dup ADD PRIMARY KEY (id)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
    assert_eq!(text(&mut session, "SELECT count(*) FROM dup"), "2");

    session
        .execute("CREATE TABLE nulls (id BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO nulls VALUES (NULL)", &[])
        .unwrap();
    let error = session
        .execute("ALTER TABLE nulls ADD PRIMARY KEY (id)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23502");
}

#[test]
fn add_drop_column_if_exists_and_rename_constraint() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t ADD COLUMN IF NOT EXISTS note TEXT", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t ADD COLUMN IF NOT EXISTS note TEXT", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t DROP COLUMN IF EXISTS missing", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t ADD COLUMN email TEXT", &[])
        .unwrap();
    session
        .execute(
            "ALTER TABLE t ADD CONSTRAINT t_email_key UNIQUE (email)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "ALTER TABLE t RENAME CONSTRAINT t_email_key TO t_email_unique",
            &[],
        )
        .unwrap();
    session
        .execute(
            "ALTER TABLE t RENAME CONSTRAINT t_email_unique TO t_email_key",
            &[],
        )
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT count(*) FROM pg_constraint WHERE conname = 't_email_key'"
        ),
        "1"
    );
}

#[test]
fn drop_primary_key_rekeys_rows() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE INDEX t_name ON t (name)", &[])
        .unwrap();
    session
        .execute("INSERT INTO t VALUES (1, 'one'), (2, 'two')", &[])
        .unwrap();
    session
        .execute("ALTER TABLE t DROP CONSTRAINT t_pkey", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM t"), "2");
    assert_eq!(
        text(&mut session, "SELECT id FROM t WHERE name = 'two'"),
        "2"
    );
    session
        .execute("INSERT INTO t VALUES (1, 'duplicate id now allowed')", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM t"), "3");
    assert_eq!(
        text(&mut session, "SELECT count(*) FROM t WHERE name = 'two'"),
        "1"
    );
}

#[test]
fn drop_primary_key_checks_inbound_foreign_keys() {
    let mut session = session();
    session
        .execute("CREATE TABLE p (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE c (id BIGINT PRIMARY KEY, pid BIGINT REFERENCES p(id))",
            &[],
        )
        .unwrap();
    let error = session
        .execute("ALTER TABLE p DROP CONSTRAINT p_pkey", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "2BP01");
    session
        .execute("ALTER TABLE p DROP CONSTRAINT p_pkey CASCADE", &[])
        .unwrap();
    session
        .execute("INSERT INTO p VALUES (1), (1)", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM p"), "2");
}

#[test]
fn alter_column_type_with_using() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    session.execute("CREATE INDEX t_v ON t (v)", &[]).unwrap();
    session
        .execute("INSERT INTO t VALUES (1, '1'), (2, '2')", &[])
        .unwrap();
    session
        .execute(
            "ALTER TABLE t ALTER COLUMN v TYPE BIGINT USING v::BIGINT",
            &[],
        )
        .unwrap();
    assert_eq!(text(&mut session, "SELECT sum(v) FROM t"), "3");
    assert_eq!(text(&mut session, "SELECT id FROM t WHERE v = 2"), "2");
    session.execute("INSERT INTO t VALUES (3, 3)", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM t"), "3");
}

#[test]
fn create_table_like_options_are_explicit() {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE source (id BIGINT PRIMARY KEY, note TEXT DEFAULT 'x')",
            &[],
        )
        .unwrap();
    session
        .execute("CREATE INDEX source_note ON source (note)", &[])
        .unwrap();
    session
        .execute("CREATE TABLE copy (LIKE source)", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT is_nullable FROM information_schema.columns WHERE table_name = 'copy' AND column_name = 'id'"
        ),
        "NO"
    );
    assert!(session
        .query(
            "SELECT column_default FROM information_schema.columns WHERE table_name = 'copy' AND column_name = 'note'",
            &[]
        )
        .unwrap()
        .rows[0][0]
        .is_null());

    session
        .execute(
            "CREATE TABLE copy2 (LIKE source INCLUDING DEFAULTS INCLUDING INDEXES)",
            &[],
        )
        .unwrap();
    session
        .execute("INSERT INTO copy2 (id) VALUES (1)", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT note FROM copy2"), "x");
    let error = session
        .execute("INSERT INTO copy2 (id) VALUES (1)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");
    assert_eq!(
        text(&mut session, "SELECT id FROM copy2 WHERE note = 'x'"),
        "1"
    );

    let error = session
        .execute("CREATE TABLE copy3 (LIKE source INCLUDING NONSENSE)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
}

#[test]
fn add_column_with_primary_key_or_unique() {
    let mut session = session();
    session
        .execute("CREATE TABLE empty (name TEXT)", &[])
        .unwrap();
    session
        .execute("ALTER TABLE empty ADD COLUMN id BIGINT PRIMARY KEY", &[])
        .unwrap();
    session
        .execute("INSERT INTO empty VALUES ('a', 1)", &[])
        .unwrap();
    let error = session
        .execute("INSERT INTO empty VALUES ('b', 1)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");

    session
        .execute("CREATE TABLE existing (id BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO existing VALUES (1), (2)", &[])
        .unwrap();
    session
        .execute("ALTER TABLE existing ADD COLUMN code TEXT UNIQUE", &[])
        .unwrap();
    session
        .execute("INSERT INTO existing VALUES (3, 'x')", &[])
        .unwrap();
    let error = session
        .execute("INSERT INTO existing VALUES (4, 'x')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23505");

    let error = session
        .execute(
            "ALTER TABLE existing ADD COLUMN id2 BIGINT PRIMARY KEY",
            &[],
        )
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23502");
}

#[test]
fn create_table_like_including_all() {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE source (id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, n BIGINT, g BIGINT GENERATED ALWAYS AS (n + 1) STORED, CHECK (n > 0))",
            &[],
        )
        .unwrap();
    session
        .execute("CREATE INDEX source_n ON source (n)", &[])
        .unwrap();
    session
        .execute("COMMENT ON TABLE source IS 'source comment'", &[])
        .unwrap();
    session
        .execute("COMMENT ON COLUMN source.n IS 'n comment'", &[])
        .unwrap();

    session
        .execute("CREATE TABLE copy (LIKE source INCLUDING ALL)", &[])
        .unwrap();
    session
        .execute("INSERT INTO copy (n) VALUES (5)", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT id FROM copy"), "1");
    assert_eq!(text(&mut session, "SELECT g FROM copy"), "6");
    let error = session
        .execute("INSERT INTO copy (n) VALUES (-1)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23514");
    assert_eq!(
        text(&mut session, "SELECT obj_description('copy')"),
        "source comment"
    );
    assert_eq!(
        text(&mut session, "SELECT col_description('copy.n')"),
        "n comment"
    );
    let error = session
        .execute("INSERT INTO copy (id, n) VALUES (1, 2)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "428C9");
}

#[test]
fn attach_and_detach_partition() {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE p (id BIGINT NOT NULL) PARTITION BY RANGE (id)",
            &[],
        )
        .unwrap();
    session
        .execute("CREATE TABLE c (id BIGINT NOT NULL)", &[])
        .unwrap();
    session
        .execute("INSERT INTO c VALUES (5), (15)", &[])
        .unwrap();
    let error = session
        .execute(
            "ALTER TABLE p ATTACH PARTITION c FOR VALUES FROM (0) TO (10)",
            &[],
        )
        .unwrap_err();
    assert_eq!(error.sqlstate(), "23514");
    session.execute("DELETE FROM c WHERE id = 15", &[]).unwrap();
    session
        .execute(
            "ALTER TABLE p ATTACH PARTITION c FOR VALUES FROM (0) TO (10)",
            &[],
        )
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM p"), "1");
    session.execute("INSERT INTO p VALUES (7)", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM p"), "2");

    session
        .execute("ALTER TABLE p DETACH PARTITION c", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM p"), "0");
    assert_eq!(text(&mut session, "SELECT count(*) FROM c"), "2");
}
