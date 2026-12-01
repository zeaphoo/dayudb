//! `ALTER SCHEMA ... RENAME`：元数据、行、索引、序列、视图、注释、外键、分区。

use std::sync::Arc;

use dayudb::Session;
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn text(session: &mut Session, sql: &str) -> String {
    session.query(sql, &[]).unwrap().rows[0][0].format()
}

fn setup() -> Session {
    let mut session = session();
    session.execute("CREATE SCHEMA a", &[]).unwrap();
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
        .execute("COMMENT ON TABLE a.t IS 'hello'", &[])
        .unwrap();
    session
        .execute("CREATE TABLE a.n (id BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO a.n VALUES (10), (20)", &[])
        .unwrap();
    session.execute("CREATE SEQUENCE a.s", &[]).unwrap();
    session
        .execute("CREATE TABLE a.serial (id SERIAL PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute("CREATE VIEW a.v AS SELECT id, name FROM a.t", &[])
        .unwrap();
    session
        .execute("CREATE MATERIALIZED VIEW a.mv AS SELECT id FROM a.t", &[])
        .unwrap();
    session
        .execute("CREATE TABLE a.p (id BIGINT PRIMARY KEY)", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE a.c (id BIGINT PRIMARY KEY, pid BIGINT REFERENCES a.p(id))",
            &[],
        )
        .unwrap();
    session
        .execute(
            "CREATE TABLE a.pt (id BIGINT NOT NULL) PARTITION BY RANGE (id)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "CREATE TABLE a.pt1 PARTITION OF a.pt FOR VALUES FROM (0) TO (100)",
            &[],
        )
        .unwrap();
    session.execute("INSERT INTO a.pt VALUES (5)", &[]).unwrap();
    session
}

#[test]
fn rename_schema_moves_all_objects() {
    let mut session = setup();
    session.execute("ALTER SCHEMA a RENAME TO b", &[]).unwrap();

    assert_eq!(text(&mut session, "SELECT count(*) FROM b.t"), "2");
    assert_eq!(
        text(&mut session, "SELECT id FROM b.t WHERE name = 'two'"),
        "2"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT count(*) FROM pg_tables WHERE schemaname = 'b'"
        ),
        "7"
    );
    assert_eq!(
        session
            .execute("SELECT count(*) FROM a.t", &[])
            .unwrap_err()
            .sqlstate(),
        "3F000"
    );
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.v"), "2");
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.mv"), "2");
    session
        .execute("REFRESH MATERIALIZED VIEW b.mv", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.mv"), "2");
    assert_eq!(
        text(&mut session, "SELECT id FROM b.n ORDER BY id LIMIT 1"),
        "10"
    );
    session.execute("INSERT INTO b.n VALUES (30)", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.n"), "3");
    assert_eq!(text(&mut session, "SELECT nextval('b.s')"), "1");
    session
        .execute("INSERT INTO b.serial DEFAULT VALUES", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT id FROM b.serial"), "1");
    assert_eq!(text(&mut session, "SELECT obj_description('b.t')"), "hello");
    session.execute("INSERT INTO b.p VALUES (1)", &[]).unwrap();
    session
        .execute("INSERT INTO b.c VALUES (1, 1)", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.pt"), "1");
    session.execute("INSERT INTO b.pt VALUES (6)", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.pt"), "2");
    assert_eq!(
        text(
            &mut session,
            "SELECT relnamespace FROM pg_class WHERE relname = 't'"
        ),
        text(
            &mut session,
            "SELECT oid FROM pg_namespace WHERE nspname = 'b'"
        )
    );
}

#[test]
fn rename_schema_errors() {
    let mut session = session();
    session.execute("CREATE SCHEMA a", &[]).unwrap();
    session.execute("CREATE SCHEMA b", &[]).unwrap();
    let error = session
        .execute("ALTER SCHEMA missing RENAME TO c", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "3F000");
    let error = session
        .execute("ALTER SCHEMA a RENAME TO b", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42P07");
    let error = session
        .execute("ALTER SCHEMA public RENAME TO c", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "2BP01");
    let error = session
        .execute("ALTER SCHEMA a RENAME TO pg_catalog", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42939");
}

#[test]
fn rename_schema_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let database = dayudb::Database::open(dir.path()).unwrap();
        let mut session = database.connect();
        session.execute("CREATE SCHEMA a", &[]).unwrap();
        session
            .execute("CREATE TABLE a.t (id BIGINT PRIMARY KEY)", &[])
            .unwrap();
        session.execute("INSERT INTO a.t VALUES (1)", &[]).unwrap();
        session.execute("ALTER SCHEMA a RENAME TO b", &[]).unwrap();
    }
    let database = dayudb::Database::open(dir.path()).unwrap();
    let mut session = database.connect();
    assert_eq!(text(&mut session, "SELECT count(*) FROM b.t"), "1");
    assert_eq!(
        session
            .execute("SELECT * FROM a.t", &[])
            .unwrap_err()
            .sqlstate(),
        "3F000"
    );
}
