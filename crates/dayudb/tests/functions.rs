//! 常用标量函数：条件、字符串、数学、时间。

use std::sync::Arc;

use dayudb::{Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn text(session: &mut Session, sql: &str) -> String {
    let result = session.query(sql, &[]).unwrap();
    result.rows[0][0].format()
}

fn error(session: &mut Session, sql: &str) -> String {
    session.query(sql, &[]).unwrap_err().sqlstate().to_string()
}

#[test]
fn conditional_functions() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT coalesce(NULL, NULL, 7)"), "7");
    assert_eq!(text(&mut session, "SELECT coalesce(NULL, 'x')"), "x");
    assert_eq!(text(&mut session, "SELECT greatest(1, 5, 3)"), "5");
    assert_eq!(text(&mut session, "SELECT least('b', 'a', 'c')"), "a");
    // 忽略 NULL；全 NULL 返回 NULL。
    assert_eq!(text(&mut session, "SELECT greatest(1, NULL, 2)"), "2");
    assert_eq!(
        session.query("SELECT least(NULL, NULL)", &[]).unwrap().rows[0][0],
        Value::Null
    );
}

#[test]
fn string_functions() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT length('héllo')"), "5");
    assert_eq!(text(&mut session, "SELECT octet_length('héllo')"), "6");
    assert_eq!(text(&mut session, "SELECT upper('aB')"), "AB");
    assert_eq!(text(&mut session, "SELECT lower('aB')"), "ab");
    assert_eq!(text(&mut session, "SELECT substr('abcdef', 2, 3)"), "bcd");
    assert_eq!(text(&mut session, "SELECT substring('abcdef', 3)"), "cdef");
    assert_eq!(text(&mut session, "SELECT replace('a-b', '-', '+')"), "a+b");
    assert_eq!(text(&mut session, "SELECT trim('  x  ')"), "x");
    assert_eq!(text(&mut session, "SELECT btrim('xxaxx', 'x')"), "a");
    assert_eq!(
        text(&mut session, "SELECT concat('a', NULL, 1, true)"),
        "a1t"
    );
    assert_eq!(text(&mut session, "SELECT left('abcdef', 3)"), "abc");
    assert_eq!(text(&mut session, "SELECT right('abcdef', -2)"), "cdef");
    assert_eq!(text(&mut session, "SELECT strpos('abcdef', 'cd')"), "3");
    assert_eq!(text(&mut session, "SELECT repeat('ab', 3)"), "ababab");
    assert_eq!(text(&mut session, "SELECT reverse('abc')"), "cba");
    assert_eq!(text(&mut session, "SELECT lpad('7', 3, '0')"), "007");
    assert_eq!(text(&mut session, "SELECT rpad('7', 3, '0')"), "700");
    assert_eq!(text(&mut session, "SELECT lpad('abcdef', 3)"), "abc");
    // NULL 传播
    assert_eq!(
        session.query("SELECT upper(NULL)", &[]).unwrap().rows[0][0],
        Value::Null
    );
    // 类型错误
    assert_eq!(error(&mut session, "SELECT length(1)"), "42883");
}

#[test]
fn math_functions() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT abs(-3)"), "3");
    assert_eq!(text(&mut session, "SELECT abs(-2.5)"), "2.5");
    assert_eq!(text(&mut session, "SELECT mod(7, 3)"), "1");
    assert_eq!(text(&mut session, "SELECT mod(7.5, 2)"), "1.5");
    assert_eq!(text(&mut session, "SELECT sqrt(9)"), "3.0");
    assert_eq!(text(&mut session, "SELECT power(2, 10)"), "1024.0");
    assert_eq!(text(&mut session, "SELECT round(2.5)"), "3.0");
    assert_eq!(text(&mut session, "SELECT round(-2.5)"), "-3.0");
    assert_eq!(text(&mut session, "SELECT round(12.345, 2)"), "12.35");
    assert_eq!(text(&mut session, "SELECT floor(2.9)"), "2.0");
    assert_eq!(text(&mut session, "SELECT ceil(2.1)"), "3.0");
    assert_eq!(text(&mut session, "SELECT trunc(-2.9)"), "-2.0");
    assert_eq!(error(&mut session, "SELECT sqrt(-1)"), "2201F");
    assert_eq!(error(&mut session, "SELECT mod(1, 0)"), "22012");
}

#[test]
fn time_functions() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT now() IS NOT NULL"), "t");
    assert_eq!(
        text(&mut session, "SELECT current_timestamp IS NOT NULL"),
        "t"
    );
    assert_eq!(text(&mut session, "SELECT current_date IS NOT NULL"), "t");
    assert_eq!(text(&mut session, "SELECT current_time IS NOT NULL"), "t");

    let year = text(
        &mut session,
        "SELECT extract(year from CAST('2021-03-04 05:06:07' AS TIMESTAMP))",
    );
    assert_eq!(year, "2021");
    let dow = text(
        &mut session,
        "SELECT extract(dow from CAST('2021-03-04' AS DATE))",
    );
    assert_eq!(dow, "4");
    let epoch = text(
        &mut session,
        "SELECT extract(epoch from CAST('1970-01-01 00:00:10' AS TIMESTAMP))",
    );
    assert_eq!(epoch, "10");
    assert_eq!(
        error(&mut session, "SELECT extract(nonsense from now())"),
        "22023"
    );
}

#[test]
fn functions_work_in_where_and_order_by() {
    let mut session = session();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session
        .execute(
            "INSERT INTO t VALUES (1, 'Alice'), (2, 'bob'), (3, NULL)",
            &[],
        )
        .unwrap();
    let rows = session
        .query(
            "SELECT id FROM t WHERE lower(name) = 'alice' OR name IS NULL ORDER BY id",
            &[],
        )
        .unwrap();
    assert_eq!(rows.rows.len(), 2);
    let rows = session
        .query("SELECT coalesce(name, '?') FROM t ORDER BY id", &[])
        .unwrap();
    assert_eq!(rows.rows[2][0], Value::Text("?".into()));
}

#[test]
fn sql_standard_return_function_body() {
    let mut session = session();
    session
        .execute(
            "CREATE FUNCTION add1(n BIGINT) RETURNS BIGINT
             LANGUAGE SQL IMMUTABLE STRICT PARALLEL SAFE LEAKPROOF
             RETURN n + 1",
            &[],
        )
        .unwrap();
    assert_eq!(text(&mut session, "SELECT add1(41)"), "42");
}

#[test]
fn position_in_syntax() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT position('bc' IN 'abcd')"), "2");
    assert_eq!(text(&mut session, "SELECT position('zz' IN 'abcd')"), "0");
}
