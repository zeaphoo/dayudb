//! M5i：JSONB 类型与运算符。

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

#[test]
fn jsonb_is_canonical_and_queryable() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, doc JSONB)");
    exec(
        &db,
        r#"INSERT INTO t VALUES (1, '{"b": 2, "a": 1, "n": 1.50}'::jsonb)"#,
    );
    // 对象键有序、数字归一化。
    assert_eq!(
        one(&db, "SELECT doc FROM t"),
        r#"{"a": 1, "b": 2, "n": 1.5}"#
    );
    assert_eq!(one(&db, "SELECT doc -> 'a' FROM t"), "1");
    assert_eq!(one(&db, "SELECT doc ->> 'b' FROM t"), "2");
    assert_eq!(one(&db, "SELECT doc -> 'missing' FROM t"), "NULL");
}

#[test]
fn jsonb_arrays_and_path_extraction() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, doc JSONB)");
    exec(
        &db,
        r#"INSERT INTO t VALUES (1, '{"tags": ["a", "b"], "meta": {"depth": 3}}'::jsonb)"#,
    );
    assert_eq!(one(&db, "SELECT doc -> 'tags' -> 1 FROM t"), "\"b\"");
    assert_eq!(one(&db, "SELECT doc -> 'tags' ->> -1 FROM t"), "b");
    assert_eq!(
        one(
            &db,
            "SELECT jsonb_extract_path(doc, 'meta', 'depth') FROM t"
        ),
        "3"
    );
    assert_eq!(
        one(
            &db,
            "SELECT jsonb_extract_path_text(doc, 'tags', '0') FROM t"
        ),
        "a"
    );
    assert_eq!(
        one(&db, "SELECT jsonb_array_length(doc -> 'tags') FROM t"),
        "2"
    );
    assert_eq!(
        one(&db, "SELECT jsonb_typeof(doc -> 'meta') FROM t"),
        "object"
    );
}

#[test]
fn jsonb_containment_and_existence() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, doc JSONB)");
    exec(
        &db,
        r#"INSERT INTO t VALUES (1, '{"a": 1, "b": {"c": 2}}'::jsonb), (2, '{"a": 9}'::jsonb)"#,
    );
    let rows = exec(
        &db,
        r#"SELECT id FROM t WHERE doc @> '{"b": {"c": 2}}'::jsonb"#,
    );
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(rows.rows[0][0].format(), "1");
    let exists = exec(&db, "SELECT id FROM t WHERE doc ? 'a' ORDER BY id");
    assert_eq!(exists.rows.len(), 2);
}

#[test]
fn jsonb_build_and_cast_roundtrip() {
    let (_dir, db) = open();
    assert_eq!(
        one(&db, "SELECT jsonb_build_object('k', 1, 'v', 'text')"),
        r#"{"k": 1, "v": "text"}"#
    );
    assert_eq!(one(&db, "SELECT to_jsonb(42)"), "42");
    assert_eq!(one(&db, "SELECT '{\"a\": 1}'::jsonb::text"), r#"{"a": 1}"#);
    // 非法 JSON 在转换时报错。
    assert_eq!(state(&db, "SELECT '{oops}'::jsonb"), "22P02");
}

#[test]
fn jsonb_columns_can_be_indexed_and_sorted() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, doc JSONB)");
    exec(&db, "CREATE INDEX t_doc ON t (doc)");
    exec(
        &db,
        r#"INSERT INTO t VALUES (1, '{"k": 2}'::jsonb), (2, '{"k": 1}'::jsonb)"#,
    );
    let rows = exec(&db, "SELECT id FROM t ORDER BY doc");
    assert_eq!(rows.rows[0][0].format(), "2");
    // 建唯一索引后重复文档会冲突。
    exec(&db, "CREATE UNIQUE INDEX t_doc_unique ON t (doc)");
    assert_eq!(
        state(&db, r#"INSERT INTO t VALUES (3, '{"k": 1}'::jsonb)"#),
        "23505"
    );
}

#[test]
fn jsonb_metadata_in_catalog() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, doc JSONB)");
    assert_eq!(
        one(
            &db,
            "SELECT udt_name FROM information_schema.columns WHERE table_name = 't' AND column_name = 'doc'"
        ),
        "jsonb"
    );
    assert_eq!(
        one(
            &db,
            "SELECT format_type(atttypid, atttypmod) FROM pg_catalog.pg_attribute WHERE attname = 'doc'"
        ),
        "jsonb"
    );
}

#[test]
fn jsonb_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, doc JSONB)");
        exec(&db, r#"INSERT INTO t VALUES (1, '{"a": [1, 2]}'::jsonb)"#);
    }
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(one(&db, "SELECT doc -> 'a' ->> 1 FROM t"), "2");
}
