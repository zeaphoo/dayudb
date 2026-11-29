//! 声明类型与 typmod 的保真：`\d`、`pg_attribute`、`information_schema` 与 PG 对齐。

use std::sync::Arc;

use dayudb::{Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn text_rows(session: &mut Session, sql: &str) -> Vec<Vec<String>> {
    let result = session.query(sql, &[]).unwrap();
    result
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|value| match value {
                    Value::Null => String::new(),
                    other => other.format(),
                })
                .collect()
        })
        .collect()
}

fn setup() -> Session {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE t (
                a INTEGER,
                b SMALLINT,
                c BIGINT,
                d REAL,
                e DOUBLE PRECISION,
                f VARCHAR(20),
                g CHAR(5),
                h NUMERIC(10,2),
                i TEXT,
                j BOOLEAN,
                k TIMESTAMP(3),
                l DATE,
                m UUID,
                n JSONB,
                PRIMARY KEY (a)
            )",
            &[],
        )
        .unwrap();
    session
}

#[test]
fn format_type_reports_declared_type_and_typmod() {
    let mut session = setup();
    let rows = text_rows(
        &mut session,
        "SELECT attname, atttypid, atttypmod, format_type(atttypid, atttypmod)
         FROM pg_attribute
         WHERE attrelid = (SELECT oid FROM pg_class WHERE relname = 't') AND attnum > 0
         ORDER BY attnum",
    );
    let expected = [
        ("a", "23", "-1", "integer"),
        ("b", "21", "-1", "smallint"),
        ("c", "20", "-1", "bigint"),
        ("d", "700", "-1", "real"),
        ("e", "701", "-1", "double precision"),
        ("f", "1043", "24", "character varying(20)"),
        ("g", "1042", "9", "character(5)"),
        ("h", "1700", "655366", "numeric(10,2)"),
        ("i", "25", "-1", "text"),
        ("j", "16", "-1", "boolean"),
        ("k", "1114", "3", "timestamp(3) without time zone"),
        ("l", "1082", "-1", "date"),
        ("m", "2950", "-1", "uuid"),
        ("n", "3802", "-1", "jsonb"),
    ];
    assert_eq!(rows.len(), expected.len());
    for (row, (name, oid, typmod, formatted)) in rows.iter().zip(expected) {
        assert_eq!(row[0], name);
        assert_eq!(row[1], oid);
        assert_eq!(row[2], typmod);
        assert_eq!(row[3], formatted);
    }
}

#[test]
fn information_schema_reports_declared_types() {
    let mut session = setup();
    let rows = text_rows(
        &mut session,
        "SELECT column_name, data_type, character_maximum_length,
                numeric_precision, numeric_scale, udt_name
         FROM information_schema.columns
         WHERE table_name = 't'
         ORDER BY ordinal_position",
    );
    let expected = [
        ("a", "integer", "", "32", "0", "int4"),
        ("b", "smallint", "", "16", "0", "int2"),
        ("c", "bigint", "", "64", "0", "int8"),
        ("d", "real", "", "24", "0", "float4"),
        ("e", "double precision", "", "53", "0", "float8"),
        ("f", "character varying", "20", "", "", "varchar"),
        ("g", "character", "5", "", "", "bpchar"),
        ("h", "numeric", "", "10", "2", "numeric"),
        ("i", "text", "", "", "", "text"),
        ("j", "boolean", "", "", "", "bool"),
        ("k", "timestamp without time zone", "", "", "", "timestamp"),
        ("l", "date", "", "", "", "date"),
        ("m", "uuid", "", "", "", "uuid"),
        ("n", "jsonb", "", "", "", "jsonb"),
    ];
    assert_eq!(rows.len(), expected.len());
    for (row, expected) in rows.iter().zip(expected) {
        let actual: Vec<&str> = row.iter().map(String::as_str).collect();
        assert_eq!(
            actual,
            vec![expected.0, expected.1, expected.2, expected.3, expected.4, expected.5]
        );
    }
}

#[test]
fn alter_table_add_column_keeps_declared_type() {
    let mut session = setup();
    session
        .execute("ALTER TABLE t ADD COLUMN extra VARCHAR(10)", &[])
        .unwrap();
    let rows = text_rows(
        &mut session,
        "SELECT format_type(atttypid, atttypmod) FROM pg_attribute
         WHERE attrelid = (SELECT oid FROM pg_class WHERE relname = 't') AND attname = 'extra'",
    );
    assert_eq!(rows, vec![vec!["character varying(10)".to_string()]]);
}

#[test]
fn declared_types_still_accept_data() {
    let mut session = setup();
    session
        .execute(
            "INSERT INTO t (a, b, d, f, g, h, m, n)
             VALUES (1, 2, 3.5, 'hello', 'abc', 12.345,
                     '550e8400-e29b-41d4-a716-446655440000', '{\"k\": 1}')",
            &[],
        )
        .unwrap();
    let rows = text_rows(
        &mut session,
        "SELECT a, b, d, f, g, h, m, n FROM t WHERE a = 1",
    );
    assert_eq!(
        rows[0],
        vec![
            "1".to_string(),
            "2".to_string(),
            "3.5".to_string(),
            "hello".to_string(),
            "abc".to_string(),
            "12.35".to_string(),
            "550e8400-e29b-41d4-a716-446655440000".to_string(),
            "{\"k\": 1}".to_string(),
        ]
    );
}

#[test]
fn char_and_varchar_lengths_are_parsed() {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE widths (id BIGINT PRIMARY KEY, a VARCHAR, b VARCHAR(1), c CHAR, d CHAR(255))",
            &[],
        )
        .unwrap();
    let rows = text_rows(
        &mut session,
        "SELECT attname, format_type(atttypid, atttypmod) FROM pg_attribute
         WHERE attrelid = (SELECT oid FROM pg_class WHERE relname = 'widths') AND attnum > 0
         ORDER BY attnum",
    );
    let expected = [
        ("id", "bigint"),
        ("a", "character varying"),
        ("b", "character varying(1)"),
        ("c", "character(1)"),
        ("d", "character(255)"),
    ];
    assert_eq!(rows.len(), expected.len());
    for (row, (name, ty)) in rows.iter().zip(expected) {
        assert_eq!(row[0], name);
        assert_eq!(row[1], ty);
    }
}

#[test]
fn named_types_render_in_format_type() {
    let mut session = session();
    session
        .execute("CREATE TYPE mood AS ENUM ('sad', 'ok')", &[])
        .unwrap();
    session
        .execute("CREATE TABLE e (id BIGINT PRIMARY KEY, m mood)", &[])
        .unwrap();
    let rows = text_rows(
        &mut session,
        "SELECT format_type(atttypid, atttypmod) FROM pg_attribute
         WHERE attrelid = (SELECT oid FROM pg_class WHERE relname = 'e') AND attname = 'm'",
    );
    assert_eq!(rows, vec![vec!["mood".to_string()]]);
}
