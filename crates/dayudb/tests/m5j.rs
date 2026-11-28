//! M5j：`UUID`、`ENUM`、`DOMAIN`。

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

fn one(db: &Database, sql: &str) -> String {
    exec(db, sql).rows[0][0].format()
}

fn state(db: &Database, sql: &str) -> String {
    match db.connect().execute(sql, &[]) {
        Ok(result) => panic!("{sql} unexpectedly succeeded: {:?}", result.rows),
        Err(error) => error.sqlstate().to_string(),
    }
}

// ---------------------------------------------------------------------------
// UUID
// ---------------------------------------------------------------------------

#[test]
fn uuid_normalizes_and_roundtrips() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, ref UUID)");
    exec(
        &db,
        "INSERT INTO t VALUES (1, 'A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11'::uuid)",
    );
    assert_eq!(
        one(&db, "SELECT ref FROM t"),
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"
    );
    // 无连字符输入同样接受。
    exec(
        &db,
        "INSERT INTO t VALUES (2, 'a0eebc999c0b4ef8bb6d6bb9bd380a12'::uuid)",
    );
    assert_eq!(
        one(&db, "SELECT ref FROM t WHERE id = 2"),
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a12"
    );
    assert_eq!(state(&db, "SELECT 'not-a-uuid'::uuid"), "22P02");
}

#[test]
fn uuid_supports_index_and_metadata() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id UUID PRIMARY KEY, note TEXT)");
    exec(&db, "CREATE UNIQUE INDEX t_note ON t (note)");
    exec(
        &db,
        "INSERT INTO t VALUES ('11111111-1111-1111-1111-111111111111'::uuid, 'a')",
    );
    assert_eq!(
        one(
            &db,
            "SELECT udt_name FROM information_schema.columns WHERE table_name = 't' AND column_name = 'id'"
        ),
        "uuid"
    );
    let rows = exec(&db, "SELECT id FROM t ORDER BY id");
    assert_eq!(rows.rows.len(), 1);
}

// ---------------------------------------------------------------------------
// ENUM
// ---------------------------------------------------------------------------

#[test]
fn enum_accepts_declared_labels_only() {
    let (_dir, db) = open();
    exec(&db, "CREATE TYPE color AS ENUM ('red', 'green', 'blue')");
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, c color)");
    exec(&db, "INSERT INTO t VALUES (1, 'red'), (2, 'blue')");
    assert_eq!(one(&db, "SELECT c FROM t WHERE id = 1"), "red");
    assert_eq!(state(&db, "INSERT INTO t VALUES (3, 'purple')"), "22P02");
    assert_eq!(
        state(&db, "UPDATE t SET c = 'purple' WHERE id = 1"),
        "22P02"
    );
    // 枚举列默认可空。
    exec(&db, "INSERT INTO t VALUES (4, NULL)");
    assert_eq!(one(&db, "SELECT c FROM t WHERE id = 4"), "NULL");
}

#[test]
fn enum_metadata_and_drop_rules() {
    let (_dir, db) = open();
    exec(&db, "CREATE TYPE color AS ENUM ('red', 'green')");
    let labels = exec(
        &db,
        "SELECT enumlabel FROM pg_catalog.pg_enum ORDER BY enumsortorder",
    );
    assert_eq!(
        labels
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>(),
        vec!["red".to_string(), "green".to_string()]
    );
    let typ = exec(
        &db,
        "SELECT typname, typtype FROM pg_catalog.pg_type WHERE typname = 'color'",
    );
    assert_eq!(typ.rows[0][0].format(), "color");
    assert_eq!(typ.rows[0][1].format(), "e");

    assert_eq!(state(&db, "CREATE TYPE color AS ENUM ('x')"), "42710");
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, c color)");
    assert_eq!(state(&db, "DROP TYPE color"), "2BP01");
    exec(&db, "DROP TABLE t");
    exec(&db, "DROP TYPE color");
    exec(&db, "DROP TYPE IF EXISTS color");
    assert_eq!(state(&db, "DROP TYPE color"), "42704");
}

// ---------------------------------------------------------------------------
// DOMAIN
// ---------------------------------------------------------------------------

#[test]
fn domain_applies_default_not_null_and_check() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE DOMAIN positive AS BIGINT NOT NULL DEFAULT 1 CHECK (VALUE > 0)",
    );
    exec(
        &db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, amount positive)",
    );
    // 默认值来自 domain。
    exec(&db, "INSERT INTO t (id) VALUES (1)");
    assert_eq!(one(&db, "SELECT amount FROM t WHERE id = 1"), "1");
    // CHECK 生效。
    exec(&db, "INSERT INTO t VALUES (2, 5)");
    assert_eq!(state(&db, "INSERT INTO t VALUES (3, -1)"), "23514");
    // NOT NULL 生效（显式 NULL 被拒绝）。
    assert_eq!(state(&db, "INSERT INTO t VALUES (4, NULL)"), "23502");
    assert_eq!(
        one(
            &db,
            "SELECT udt_name FROM information_schema.columns WHERE table_name = 't' AND column_name = 'amount'"
        ),
        "positive"
    );
}

#[test]
fn domain_metadata_and_drop_rules() {
    let (_dir, db) = open();
    exec(
        &db,
        "CREATE DOMAIN ratio AS NUMERIC(5,2) CHECK (VALUE >= 0)",
    );
    let typ = exec(
        &db,
        "SELECT typname, typtype, typnotnull FROM pg_catalog.pg_type WHERE typname = 'ratio'",
    );
    assert_eq!(typ.rows[0][1].format(), "d");
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, r ratio)");
    assert_eq!(state(&db, "DROP DOMAIN ratio"), "2BP01");
    exec(&db, "DROP TABLE t");
    exec(&db, "DROP DOMAIN ratio");
    exec(&db, "DROP DOMAIN IF EXISTS ratio");
    assert_eq!(state(&db, "DROP DOMAIN ratio"), "42704");
}

#[test]
fn unknown_named_type_is_rejected() {
    let (_dir, db) = open();
    assert_eq!(
        state(
            &db,
            "CREATE TABLE t (id BIGINT PRIMARY KEY, x missing_type)"
        ),
        "42704"
    );
}

#[test]
fn named_types_can_be_added_to_existing_tables() {
    let (_dir, db) = open();
    exec(&db, "CREATE TYPE color AS ENUM ('red', 'green')");
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    exec(&db, "ALTER TABLE t ADD COLUMN c color DEFAULT 'red'");
    exec(&db, "INSERT INTO t (id) VALUES (1)");
    assert_eq!(one(&db, "SELECT c FROM t"), "red");
    assert_eq!(state(&db, "INSERT INTO t VALUES (2, 'blue')"), "22P02");
}

#[test]
fn named_types_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        exec(&db, "CREATE TYPE color AS ENUM ('red', 'green')");
        exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, c color)");
        exec(&db, "INSERT INTO t VALUES (1, 'green')");
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(one(&db, "SELECT c FROM t"), "green");
    assert_eq!(state(&db, "INSERT INTO t VALUES (2, 'blue')"), "22P02");
}

#[test]
fn backup_roundtrip_preserves_named_types() {
    let (_dir, source) = open();
    exec(&source, "CREATE TYPE color AS ENUM ('red', 'green')");
    exec(
        &source,
        "CREATE DOMAIN positive AS BIGINT NOT NULL DEFAULT 1 CHECK (VALUE > 0)",
    );
    exec(
        &source,
        "CREATE TABLE t (id UUID PRIMARY KEY, c color, amount positive)",
    );
    exec(
        &source,
        "INSERT INTO t VALUES ('a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid, 'green', 5)",
    );
    let sql = dayudb::dump(&source).unwrap();
    assert!(
        sql.contains("CREATE TYPE color AS ENUM ('red', 'green')"),
        "{sql}"
    );
    assert!(sql.contains("CREATE DOMAIN positive AS BIGINT"), "{sql}");
    assert!(sql.contains("amount positive"), "{sql}");

    let (_dir2, target) = open();
    dayudb::restore(&target, &sql).unwrap();
    assert_eq!(one(&target, "SELECT c FROM t"), "green");
    assert_eq!(
        one(&target, "SELECT id FROM t"),
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"
    );
    // 恢复后的约束仍然生效。
    assert_eq!(
        state(
            &target,
            "INSERT INTO t VALUES ('b0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid, 'purple', 5)"
        ),
        "22P02"
    );
    assert_eq!(
        state(
            &target,
            "INSERT INTO t VALUES ('c0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid, 'red', -1)"
        ),
        "23514"
    );
}
