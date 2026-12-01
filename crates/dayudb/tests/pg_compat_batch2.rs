//! PG 兼容小项：嵌套注释、POSITION、DELETE 别名、函数列名、布尔与 ||。

use std::sync::Arc;

use dayudb::{Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn text(session: &mut Session, sql: &str) -> String {
    session.query(sql, &[]).unwrap().rows[0][0].format()
}

#[test]
fn nested_block_comments_and_position() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT /* outer /* inner */ still outer */ 1"),
        "1"
    );
    assert_eq!(text(&mut session, "SELECT position('bc' IN 'abcd')"), "2");
    assert_eq!(text(&mut session, "SELECT position('zz' IN 'abcd')"), "0");
}

#[test]
fn function_output_labels() {
    let mut session = session();
    let result = session.query("SELECT char_length('abc')", &[]).unwrap();
    assert_eq!(result.columns[0].name, "char_length");
    let result = session.query("SELECT 1 + 1", &[]).unwrap();
    assert_eq!(result.columns[0].name, "?column?");
}

#[test]
fn delete_supports_alias() {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE delete_alias (id BIGINT PRIMARY KEY, note TEXT)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "INSERT INTO delete_alias VALUES (1, 'a'), (2, 'b'), (3, 'c')",
            &[],
        )
        .unwrap();
    let deleted = session
        .execute("DELETE FROM delete_alias AS d WHERE d.id = 2", &[])
        .unwrap();
    assert_eq!(deleted.affected, 1);
    let rows = session
        .query("SELECT id FROM delete_alias ORDER BY id", &[])
        .unwrap();
    assert_eq!(rows.rows.len(), 2);

    let error = session
        .query("DELETE FROM delete_alias d WHERE delete_alias.id = 1", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42P01");
    assert!(error.to_string().contains("delete_alias"));
}

#[test]
fn boolean_input_casts_and_functions() {
    let mut session = session();
    for (input, expected) in [
        ("t", "t"),
        ("tr", "t"),
        ("true", "t"),
        ("y", "t"),
        ("yes", "t"),
        ("on", "t"),
        ("1", "t"),
        ("f", "f"),
        ("fa", "f"),
        ("false", "f"),
        ("n", "f"),
        ("no", "f"),
        ("of", "f"),
        ("off", "f"),
        ("0", "f"),
        ("   true   ", "t"),
    ] {
        assert_eq!(
            text(&mut session, &format!("SELECT bool '{input}'")),
            expected,
            "{input}"
        );
    }
    assert_eq!(text(&mut session, "SELECT 1::boolean"), "t");
    assert_eq!(text(&mut session, "SELECT 0::boolean"), "f");
    assert_eq!(
        session
            .query("SELECT bool 'test'", &[])
            .unwrap_err()
            .sqlstate(),
        "22P02"
    );
    assert_eq!(text(&mut session, "SELECT booleq(true, true)"), "t");
    assert_eq!(text(&mut session, "SELECT booleq(true, false)"), "f");
    assert_eq!(text(&mut session, "SELECT boolne(true, false)"), "t");
    assert_eq!(text(&mut session, "SELECT true::text"), "true");
    assert_eq!(text(&mut session, "SELECT false::text"), "false");
}

#[test]
fn concat_coerces_other_side_to_text() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT 'v: ' || 42"), "v: 42");
    assert_eq!(text(&mut session, "SELECT 'four: ' || 2 + 2"), "four: 4");
    assert_eq!(text(&mut session, "SELECT 42 || '!'"), "42!");
    assert_eq!(text(&mut session, "SELECT 'a' || true"), "atrue");
    let error = session.query("SELECT 1 || 2", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42883");
    let value = session
        .query("SELECT '\\x61'::bytea || '\\x62'::bytea", &[])
        .unwrap()
        .rows[0][0]
        .clone();
    assert!(matches!(value, Value::Bytea(_)));
}

#[test]
fn string_helpers_used_by_upstream() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT concat_ws('#', 1, 2, NULL, 3)"),
        "1#2#3"
    );
    assert_eq!(
        text(&mut session, "SELECT concat_ws(',', 10, 20, NULL, 30)"),
        "10,20,30"
    );
    assert_eq!(
        text(&mut session, "SELECT concat_ws(NULL, 10, 20) IS NULL"),
        "t"
    );
    assert_eq!(text(&mut session, r"SELECT quote_literal('')"), "''");
    assert_eq!(
        text(&mut session, r"SELECT quote_literal('abc''')"),
        "'abc'''"
    );
    assert_eq!(text(&mut session, r"SELECT quote_literal(E'\\')"), r"E'\\'");
    assert_eq!(
        text(&mut session, "SELECT to_date('20100309', 'YYYYMMDD')"),
        "2010-03-09"
    );
}

#[test]
fn format_function() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT format('Hello')"), "Hello");
    assert_eq!(
        text(&mut session, "SELECT format('Hello %s', 'World')"),
        "Hello World"
    );
    assert_eq!(text(&mut session, "SELECT format('Hello %%')"), "Hello %");
    assert_eq!(
        text(
            &mut session,
            "SELECT format('INSERT INTO %I VALUES(%L,%L)', 'mytab', 10, 'Hello')"
        ),
        "INSERT INTO mytab VALUES('10','Hello')"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT format('%s%s%s', 'Hello', NULL, 'World')"
        ),
        "HelloWorld"
    );
    assert_eq!(
        text(&mut session, "SELECT format('%1$s %3$s', 1, 2, 3)"),
        "1 3"
    );
    assert_eq!(
        session
            .query("SELECT format('Hello %s %s', 'World')", &[])
            .unwrap_err()
            .sqlstate(),
        "22023"
    );
    assert_eq!(
        session
            .query("SELECT format('INSERT INTO %I VALUES(%L)', NULL, 1)", &[])
            .unwrap_err()
            .sqlstate(),
        "22023"
    );
    assert_eq!(
        session
            .query("SELECT format('Hello %x', 1)", &[])
            .unwrap_err()
            .sqlstate(),
        "22023"
    );
}

#[test]
fn generate_series_as_srf() {
    let mut session = session();
    let result = session.query("SELECT generate_series(1, 3)", &[]).unwrap();
    assert_eq!(
        result
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>(),
        vec!["1", "2", "3"]
    );
    let result = session
        .query("SELECT generate_series(1, 5, 2)", &[])
        .unwrap();
    assert_eq!(
        result
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>(),
        vec!["1", "3", "5"]
    );
    assert_eq!(
        session
            .query("SELECT generate_series(1, 5, 0)", &[])
            .unwrap_err()
            .sqlstate(),
        "22023"
    );
}

#[test]
fn null_counts_and_size_helpers() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT num_nulls(1, NULL, NULL)"), "2");
    assert_eq!(text(&mut session, "SELECT num_nonnulls(1, NULL, 2)"), "2");
    assert_eq!(text(&mut session, "SELECT pg_size_bytes('1kB')"), "1024");
    assert_eq!(
        text(&mut session, "SELECT pg_size_bytes('1.5 GB')"),
        "1610612736"
    );
    assert_eq!(
        text(&mut session, "SELECT pg_size_pretty(10239::bigint)"),
        "10239 bytes"
    );
    assert_eq!(
        text(&mut session, "SELECT pg_size_pretty(1000000::bigint)"),
        "977 kB"
    );
    assert_eq!(
        text(&mut session, "SELECT pg_size_pretty(10240::bigint)"),
        "10 kB"
    );
}

#[test]
fn generate_series_in_from_and_nested_srf() {
    let mut session = session();
    let result = session
        .query("SELECT * FROM generate_series(1, 3)", &[])
        .unwrap();
    assert_eq!(result.columns[0].name, "generate_series");
    assert_eq!(
        result
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>(),
        vec!["1", "2", "3"]
    );

    let result = session
        .query("SELECT generate_series(1, generate_series(1, 3))", &[])
        .unwrap();
    assert_eq!(
        result
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>(),
        vec!["1", "1", "2", "1", "2", "3"]
    );
    let result = session
        .query(
            "SELECT generate_series(generate_series(1,3), generate_series(2, 4))",
            &[],
        )
        .unwrap();
    assert_eq!(
        result
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>(),
        vec!["1", "2", "2", "3", "3", "4"]
    );

    let error = session
        .query(
            "SELECT * FROM generate_series(1, generate_series(1, 3))",
            &[],
        )
        .unwrap_err();
    assert_eq!(error.sqlstate(), "0A000");
}

#[test]
fn variadic_array_arguments() {
    let mut session = session();
    assert_eq!(
        text(
            &mut session,
            "SELECT format('%s, %s', variadic array['Hello', 'World'])"
        ),
        "Hello, World"
    );
    assert_eq!(
        text(&mut session, "SELECT concat(variadic array[1, 2, 3])"),
        "123"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT concat_ws(',', variadic array[1, 2, 3])"
        ),
        "1,2,3"
    );
    assert_eq!(
        text(&mut session, "SELECT concat_ws(',', variadic NULL::int[])"),
        ""
    );
}

#[test]
fn string_agg_aggregate() {
    let mut session = session();
    session
        .execute("CREATE TABLE agg_test (g TEXT, v TEXT)", &[])
        .unwrap();
    session
        .execute(
            "INSERT INTO agg_test VALUES ('a', 'x'), ('a', 'y'), ('b', 'z'), ('a', NULL)",
            &[],
        )
        .unwrap();
    let result = session
        .query(
            "SELECT g, string_agg(v, ',') FROM agg_test GROUP BY g ORDER BY g",
            &[],
        )
        .unwrap();
    assert_eq!(
        result
            .rows
            .iter()
            .map(|row| (row[0].format(), row[1].format()))
            .collect::<Vec<_>>(),
        vec![
            ("a".to_string(), "x,y".to_string()),
            ("b".to_string(), "z".to_string()),
        ]
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT string_agg(v, '-') FROM agg_test WHERE v IS NOT NULL"
        ),
        "x-y-z"
    );
}

#[test]
fn format_width_and_precision() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT format('>>%10s<<', 'Hello')"),
        ">>     Hello<<"
    );
    assert_eq!(
        text(&mut session, "SELECT format('>>%-10s<<', 'Hello')"),
        ">>Hello     <<"
    );
    assert_eq!(
        text(&mut session, "SELECT format('>>%10s<<', NULL)"),
        ">>          <<"
    );
    assert_eq!(
        text(&mut session, "SELECT format('>>%2$*1$L<<', 10, 'Hello')"),
        ">>   'Hello'<<"
    );
    assert_eq!(
        text(&mut session, "SELECT format('>>%2$*1$L<<', -10, NULL)"),
        ">>NULL      <<"
    );
    assert_eq!(
        text(&mut session, "SELECT format('>>%*s<<', 10, 'Hello')"),
        ">>     Hello<<"
    );
    assert_eq!(
        text(&mut session, "SELECT format('>>%*1$s<<', 10, 'Hello')"),
        ">>     Hello<<"
    );
    assert_eq!(text(&mut session, "SELECT format('%.3s', 'Hello')"), "Hel");
}

#[test]
fn format_null_width_and_aggregate_arguments() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT format('>>%2$*1$L<<', NULL, 'Hello')"),
        ">>'Hello'<<"
    );
    assert_eq!(
        text(&mut session, "SELECT format('>>%2$*1$L<<', 0, 'Hello')"),
        ">>'Hello'<<"
    );
    assert_eq!(
        text(&mut session, "SELECT format('>>%2$*1$L<<', 10, NULL)"),
        ">>      NULL<<"
    );
    session
        .execute("CREATE TABLE fmt_agg (v TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO fmt_agg VALUES ('a'), ('b'), ('c')", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT format(string_agg('%s', ','), variadic array_agg(v)) FROM fmt_agg"
        ),
        "a,b,c"
    );
}

#[test]
fn array_cast_preserves_array_literal() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT '{}'::int[]"), "{}");
    assert_eq!(
        text(&mut session, "SELECT concat(variadic '{}'::int[]) = ''"),
        "t"
    );
    assert_eq!(
        text(&mut session, "SELECT concat(variadic '{1,2}'::int[])"),
        "12"
    );
}

#[test]
fn pg_input_error_info_table_function() {
    let mut session = session();
    let result = session
        .query("SELECT * FROM pg_input_error_info('junk', 'bool')", &[])
        .unwrap();
    assert_eq!(result.columns.len(), 4);
    assert_eq!(result.rows.len(), 1);
    assert_eq!(
        result.rows[0][0].format(),
        "invalid input syntax for type boolean: \"junk\""
    );
    assert_eq!(result.rows[0][3].format(), "22P02");
    assert!(session
        .query("SELECT * FROM pg_input_error_info('true', 'bool')", &[])
        .unwrap()
        .rows
        .is_empty());
}

#[test]
fn size_helpers_match_pg_boundaries() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT pg_size_pretty(10485247::bigint)"),
        "10239 kB"
    );
    assert_eq!(
        text(&mut session, "SELECT pg_size_pretty(10485248::bigint)"),
        "10 MB"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT pg_size_pretty(1000000000000::numeric)"
        ),
        "931 GB"
    );
    assert_eq!(
        text(&mut session, "SELECT pg_size_pretty(11528652096115048447)"),
        "10239 PB"
    );
    assert_eq!(
        session
            .query("SELECT pg_size_bytes('9223372036854775807.9')", &[])
            .unwrap_err()
            .sqlstate(),
        "22003"
    );
    let error = session
        .query("SELECT pg_size_bytes('1 AB')", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "22023");
    assert!(error.detail().unwrap_or_default().contains("AB"));
    assert!(error.hint().unwrap_or_default().contains("Valid units"));
}

#[test]
fn create_table_as_with_column_names() {
    let mut session = session();
    session
        .execute(
            "CREATE TABLE ctv (v, h, i) AS VALUES ('a', 'x', 1), ('b', 'y', 2)",
            &[],
        )
        .unwrap();
    let result = session.query("SELECT * FROM ctv ORDER BY v", &[]).unwrap();
    assert_eq!(
        result
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>(),
        vec!["v", "h", "i"]
    );
    assert_eq!(result.rows.len(), 2);
    let error = session
        .query("CREATE TABLE bad (a, b) AS SELECT 1", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
}

#[test]
fn role_options_and_session_authorization() {
    let mut session = session();
    session
        .execute(
            "CREATE ROLE regress_role REPLICATION BYPASSRLS CREATEDB LOGIN",
            &[],
        )
        .unwrap();
    session
        .execute("ALTER ROLE regress_role SUPERUSER", &[])
        .unwrap();
    session
        .execute("SET SESSION AUTHORIZATION regress_role", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT current_user()"), "regress_role");
    session
        .execute("SET SESSION AUTHORIZATION DEFAULT", &[])
        .unwrap();
    session
        .execute("ALTER ROLE regress_role RENAME TO regress_role2", &[])
        .unwrap();
    session
        .execute("SET SESSION AUTHORIZATION regress_role2", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT current_user()"), "regress_role2");
    session
        .execute("SET SESSION AUTHORIZATION DEFAULT", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT current_user()"), "dayudb");
    let error = session
        .execute("SET SESSION AUTHORIZATION missing_role", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42704");
}

#[test]
fn keyword_functions_and_description_helpers() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT current_user"), "dayudb");
    assert_eq!(text(&mut session, "SELECT current_schema"), "public");
    assert_eq!(text(&mut session, "SELECT current_database"), "main");
    assert_eq!(
        text(
            &mut session,
            "SELECT shobj_description(1, 'pg_authid') IS NULL"
        ),
        "t"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT obj_description(1, 'pg_class') IS NULL"
        ),
        "t"
    );
}

#[test]
fn create_group_aliases_role() {
    let mut session = session();
    session
        .execute("CREATE TABLE group_t (id BIGINT)", &[])
        .unwrap();
    session.execute("CREATE GROUP regress_group", &[]).unwrap();
    session
        .execute("GRANT SELECT ON group_t TO GROUP regress_group", &[])
        .unwrap();
    session
        .execute("REVOKE SELECT ON group_t FROM GROUP regress_group", &[])
        .unwrap();
    session.execute("DROP GROUP regress_group", &[]).unwrap();
}

#[test]
fn comments_and_database_privileges() {
    let mut session = session();
    session.execute("CREATE ROLE cmt_role", &[]).unwrap();
    session
        .execute("COMMENT ON ROLE cmt_role IS 'hello'", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT shobj_description('cmt_role'::regrole, 'pg_authid')"
        ),
        "hello"
    );
    session
        .execute("COMMENT ON ROLE cmt_role IS NULL", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT shobj_description('cmt_role'::regrole, 'pg_authid') IS NULL"
        ),
        "t"
    );

    session
        .execute("CREATE TABLE cmt_table (id BIGINT)", &[])
        .unwrap();
    session
        .execute("COMMENT ON TABLE cmt_table IS 'tbl'", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT obj_description('cmt_table'::regclass, 'pg_class')"
        ),
        "tbl"
    );

    session
        .execute(
            "GRANT CREATE ON DATABASE regression TO cmt_role WITH GRANT OPTION",
            &[],
        )
        .unwrap();
    session.execute("CREATE DATABASE cmt_db", &[]).unwrap();
    session.execute("CREATE ROLE cmt_nodb", &[]).unwrap();
    session
        .execute("SET SESSION AUTHORIZATION cmt_nodb", &[])
        .unwrap();
    let error = session
        .execute("CREATE DATABASE forbidden_db", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42501");
}

#[test]
fn to_char_date_time_subset() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT to_char(date '2014-12-15', 'Mon')"),
        "Dec"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT to_char(timestamp '2014-12-15 13:05:06', 'YYYY-MM-DD HH24:MI:SS')"
        ),
        "2014-12-15 13:05:06"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT to_char(date '2014-12-15', 'DD/MM/YYYY')"
        ),
        "15/12/2014"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT to_char(time '13:05:06', 'HH12:MI:SS AM')"
        ),
        "01:05:06 PM"
    );
}

#[test]
fn maintain_privilege_is_accepted() {
    let mut session = session();
    session.execute("CREATE TABLE mt (id BIGINT)", &[]).unwrap();
    session.execute("CREATE ROLE mt_role", &[]).unwrap();
    session
        .execute("GRANT MAINTAIN ON mt TO mt_role", &[])
        .unwrap();
    session
        .execute("REVOKE MAINTAIN ON mt FROM mt_role", &[])
        .unwrap();
}

#[test]
fn error_positions_and_pg_type_names() {
    let mut session = session();
    let sql = "SELECT length(42)";
    let error = session.query(sql, &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42883");
    assert!(error
        .to_string()
        .contains("function length(integer) does not exist"));
    assert_eq!(error.position(), Some(sql.find("length").unwrap()));

    let sql = "SELECT 3 || 4.0";
    let error = session.query(sql, &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42883");
    assert!(error
        .to_string()
        .contains("operator does not exist: integer || numeric"));
    assert_eq!(error.position(), Some(sql.find("||").unwrap()));
}

#[test]
fn variadic_null_and_non_array() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT concat(variadic NULL::int[]) IS NULL"),
        "t"
    );
    assert_eq!(
        text(&mut session, "SELECT concat_ws(',', variadic NULL::int[])"),
        ""
    );
    let error = session
        .query("SELECT concat_ws(',', variadic 10)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42804");
    assert!(error
        .to_string()
        .contains("VARIADIC argument must be an array"));
}

#[test]
fn limit_all_and_offset_before_limit() {
    let mut session = session();
    session
        .execute("CREATE TABLE lim (id BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO lim VALUES (1), (2), (3), (4), (5)", &[])
        .unwrap();
    let result = session
        .query("SELECT id FROM lim ORDER BY id OFFSET 2 LIMIT 2", &[])
        .unwrap();
    assert_eq!(
        result
            .rows
            .iter()
            .map(|row| row[0].format())
            .collect::<Vec<_>>(),
        vec!["3", "4"]
    );
    assert_eq!(
        session
            .query("SELECT id FROM lim LIMIT ALL", &[])
            .unwrap()
            .rows
            .len(),
        5
    );
    assert_eq!(
        session
            .query(
                "SELECT id FROM lim ORDER BY id FETCH FIRST 2 ROWS ONLY",
                &[]
            )
            .unwrap()
            .rows
            .len(),
        2
    );
    assert_eq!(
        session
            .query(
                "SELECT id FROM lim ORDER BY id FETCH FIRST 2 ROWS WITH TIES",
                &[]
            )
            .unwrap_err()
            .sqlstate(),
        "0A000"
    );
}

#[test]
fn catalog_introspection_minimal() {
    let mut session = session();
    session
        .execute("CREATE TABLE ci_t (id BIGINT, name TEXT)", &[])
        .unwrap();
    session
        .execute("CREATE VIEW ci_v AS SELECT id FROM ci_t", &[])
        .unwrap();
    assert_eq!(
        text(&mut session, "SELECT pg_get_viewdef('ci_v')"),
        "SELECT id FROM ci_t"
    );
    session
        .execute("CREATE INDEX ci_idx ON ci_t (id)", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT pg_index_column_has_property('ci_idx', 1, 'asc')"
        ),
        "t"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT pg_index_column_has_property('ci_idx', 1, 'desc')"
        ),
        "f"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT pg_index_has_property('ci_idx', 'index_scan')"
        ),
        "t"
    );
}

#[test]
fn current_setting_and_table_privileges() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT current_setting('server_version')"),
        "16.0"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT current_setting('no_such_setting', true) IS NULL"
        ),
        "t"
    );
    assert_eq!(
        session
            .query("SELECT current_setting('no_such_setting')", &[])
            .unwrap_err()
            .sqlstate(),
        "42704"
    );
    session
        .execute("CREATE TABLE priv_t (id BIGINT)", &[])
        .unwrap();
    session.execute("CREATE ROLE priv_role", &[]).unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT has_table_privilege('priv_role', 'priv_t', 'SELECT')"
        ),
        "f"
    );
    session
        .execute("GRANT SELECT ON priv_t TO priv_role", &[])
        .unwrap();
    assert_eq!(
        text(
            &mut session,
            "SELECT has_table_privilege('priv_role', 'priv_t', 'SELECT')"
        ),
        "t"
    );
}

#[test]
fn regex_and_string_helpers() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT split_part('a,b,c', ',', 2)"),
        "b"
    );
    assert_eq!(
        text(&mut session, "SELECT initcap('hello world')"),
        "Hello World"
    );
    assert_eq!(
        text(&mut session, "SELECT translate('12345', '143', 'ax')"),
        "a2x5"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT regexp_replace('foobarbaz', 'b..', 'X')"
        ),
        "fooXbaz"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT regexp_replace('foobarbaz', 'b..', 'X', 'g')"
        ),
        "fooXX"
    );
    let result = session
        .query("SELECT regexp_matches('foobarbequebaz', '(foo)(bar)')", &[])
        .unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][0].format(), "{foo,bar}");
    let result = session
        .query("SELECT regexp_matches('foobarbequebaz', 'b..', 'g')", &[])
        .unwrap();
    assert_eq!(result.rows.len(), 3);
}

#[test]
fn to_timestamp_subset() {
    let mut session = session();
    assert_eq!(
        text(
            &mut session,
            "SELECT to_timestamp('2011-12-18 13:05:06', 'YYYY-MM-DD HH24:MI:SS')"
        ),
        "2011-12-18 13:05:06"
    );
    assert_eq!(
        text(&mut session, "SELECT to_timestamp('20100309', 'YYYYMMDD')"),
        "2010-03-09 00:00:00"
    );
    assert_eq!(
        text(&mut session, "SELECT to_timestamp(0)"),
        "1970-01-01 00:00:00"
    );
}

#[test]
fn schemas_and_qualified_objects() {
    let mut session = session();
    session.execute("CREATE SCHEMA app", &[]).unwrap();
    session
        .execute("CREATE TABLE app.t (id BIGINT, name TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO app.t VALUES (1, 'x'), (2, 'y')", &[])
        .unwrap();
    assert_eq!(
        session
            .query("SELECT count(*) FROM app.t", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "2"
    );
    session.execute("CREATE TABLE t (id BIGINT)", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (9)", &[]).unwrap();
    assert_eq!(
        session
            .query("SELECT count(*) FROM app.t", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "2"
    );
    assert_eq!(
        session.query("SELECT count(*) FROM t", &[]).unwrap().rows[0][0].format(),
        "1"
    );
    assert_eq!(
        session
            .query("SELECT * FROM missing_schema.t", &[])
            .unwrap_err()
            .sqlstate(),
        "3F000"
    );
    assert_eq!(
        session
            .query("DROP SCHEMA app", &[])
            .unwrap_err()
            .sqlstate(),
        "2BP01"
    );
    session.execute("DROP SCHEMA app CASCADE", &[]).unwrap();
    assert_eq!(
        session
            .query("SELECT * FROM app.t", &[])
            .unwrap_err()
            .sqlstate(),
        "3F000"
    );
}

#[test]
fn create_table_like_columns() {
    let mut session = session();
    session
        .execute("CREATE TABLE like_src (a BIGINT, b TEXT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO like_src VALUES (1, 'x')", &[])
        .unwrap();
    session
        .execute("CREATE TABLE like_dst (LIKE like_src, c BIGINT)", &[])
        .unwrap();
    session
        .execute("INSERT INTO like_dst VALUES (2, 'y', 3)", &[])
        .unwrap();
    let result = session.query("SELECT a, b, c FROM like_dst", &[]).unwrap();
    assert_eq!(result.columns.len(), 3);
    assert_eq!(result.rows[0][0].format(), "2");
    assert_eq!(result.rows[0][1].format(), "y");
}

#[test]
fn explain_verbose_accepts_option() {
    let mut session = session();
    session.execute("CREATE TABLE ev (id BIGINT)", &[]).unwrap();
    let result = session
        .query("EXPLAIN (VERBOSE, COSTS OFF) SELECT id FROM ev", &[])
        .unwrap();
    let text = result
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Output: id"), "{text}");
}

#[test]
fn search_path_resolves_unqualified_names() {
    let mut session = session();
    session.execute("CREATE SCHEMA sp", &[]).unwrap();
    session.execute("SET search_path = sp", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT current_schema"), "sp");
    session.execute("CREATE TABLE t (id BIGINT)", &[]).unwrap();
    session.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
    assert_eq!(
        session.query("SELECT count(*) FROM t", &[]).unwrap().rows[0][0].format(),
        "1"
    );
    assert_eq!(
        session
            .query("SELECT count(*) FROM sp.t", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "1"
    );
    session.execute("SET search_path = public", &[]).unwrap();
    assert_eq!(
        session
            .query("SELECT * FROM t", &[])
            .unwrap_err()
            .sqlstate(),
        "42P01"
    );
}

#[test]
fn add_primary_key_and_set_schema() {
    let mut session = session();
    session
        .execute("CREATE TABLE apk (id BIGINT, name TEXT)", &[])
        .unwrap();
    session
        .execute("ALTER TABLE apk ADD PRIMARY KEY (id)", &[])
        .unwrap();
    session.execute("CREATE SCHEMA moved", &[]).unwrap();
    session
        .execute("ALTER TABLE apk SET SCHEMA moved", &[])
        .unwrap();
    session
        .execute("INSERT INTO moved.apk VALUES (1, 'a')", &[])
        .unwrap();
    assert_eq!(
        session
            .query("INSERT INTO moved.apk VALUES (1, 'b')", &[])
            .unwrap_err()
            .sqlstate(),
        "23505"
    );
    assert_eq!(
        session
            .query("SELECT count(*) FROM moved.apk", &[])
            .unwrap()
            .rows[0][0]
            .format(),
        "1"
    );
}

#[test]
fn datestyle_changes_date_output() {
    let mut session = session();
    assert_eq!(text(&mut session, "SELECT date '2010-03-09'"), "2010-03-09");
    session.execute("SET datestyle = 'SQL, MDY'", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT date '2010-03-09'"), "03/09/2010");
    session
        .execute("SET datestyle = 'Postgres, DMY'", &[])
        .unwrap();
    assert_eq!(text(&mut session, "SELECT date '2010-03-09'"), "09-03-2010");
    session.execute("SET datestyle = 'German'", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT date '2010-03-09'"), "09.03.2010");
    session.execute("SET datestyle = 'ISO, MDY'", &[]).unwrap();
    assert_eq!(text(&mut session, "SELECT date '2010-03-09'"), "2010-03-09");
}
