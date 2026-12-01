use dayudb::{Database, QueryResult, Value};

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

fn setup(db: &Database) {
    exec(
        db,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT NOT NULL, age BIGINT DEFAULT 18, CHECK (age >= 0))",
    );
    exec(db, "CREATE INDEX t_name_idx ON t (name)");
    exec(db, "CREATE VIEW v AS SELECT id, name FROM t");
    exec(db, "CREATE SEQUENCE s");
}

#[test]
fn psql_table_list_query_works() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        r#"SELECT n.nspname as "Schema",
  c.relname as "Name",
  CASE c.relkind WHEN 'r' THEN 'table' WHEN 'v' THEN 'view' WHEN 'm' THEN 'materialized view' WHEN 'i' THEN 'index' WHEN 'S' THEN 'sequence' WHEN 't' THEN 'TOAST table' WHEN 'f' THEN 'foreign table' WHEN 'p' THEN 'partitioned table' WHEN 'I' THEN 'partitioned index' END as "Type",
  pg_catalog.pg_get_userbyid(c.relowner) as "Owner"
FROM pg_catalog.pg_class c
     LEFT JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
     LEFT JOIN pg_catalog.pg_am am ON am.oid = c.relam
WHERE c.relkind IN ('r','p','')
      AND n.nspname <> 'pg_catalog'
      AND n.nspname !~ '^pg_toast'
      AND n.nspname <> 'information_schema'
  AND pg_catalog.pg_table_is_visible(c.oid)
ORDER BY 1,2"#,
    );
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][0].format(), "public");
    assert_eq!(result.rows[0][1].format(), "t");
    assert_eq!(result.rows[0][2].format(), "table");
    assert_eq!(result.rows[0][3].format(), "dayudb");
}

#[test]
fn psql_column_and_constraint_queries_work() {
    let (_dir, db) = open();
    setup(&db);
    let table = exec(
        &db,
        "SELECT c.oid FROM pg_catalog.pg_class c WHERE c.relname = 't'",
    );
    let oid = table.rows[0][0].format();
    let columns = exec(
        &db,
        &format!(
            "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), a.attnotnull
             FROM pg_catalog.pg_attribute a
             WHERE a.attrelid = '{oid}' AND a.attnum > 0 AND NOT a.attisdropped
             ORDER BY a.attnum"
        ),
    );
    let names: Vec<String> = columns.rows.iter().map(|row| row[0].format()).collect();
    assert_eq!(names, vec!["id", "name", "age"]);
    assert_eq!(columns.rows[0][1].format(), "bigint");
    assert_eq!(columns.rows[1][2].format(), "t");

    let constraints = exec(
        &db,
        &format!(
            "SELECT conname, contype FROM pg_catalog.pg_constraint
             WHERE conrelid = '{oid}' ORDER BY conname"
        ),
    );
    let names: Vec<String> = constraints.rows.iter().map(|row| row[0].format()).collect();
    assert!(names.contains(&"t_pkey".to_string()));
    assert!(names.iter().any(|name| name.starts_with("t_check")));
}

#[test]
fn psql_index_list_query_works() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        r#"SELECT c.relname, i.indisprimary, i.indisunique,
                  pg_catalog.pg_get_indexdef(i.indexrelid, 0, true),
                  pg_catalog.pg_get_constraintdef(con.oid, true)
           FROM pg_catalog.pg_class c
           JOIN pg_catalog.pg_index i ON i.indexrelid = c.oid
           LEFT JOIN pg_catalog.pg_constraint con
             ON con.conrelid = i.indrelid AND con.conindid = i.indexrelid
           WHERE c.relkind = 'i'
           ORDER BY i.indisprimary DESC, c.relname"#,
    );
    assert_eq!(result.rows.len(), 2);
    assert!(result.rows.iter().any(|row| row[0].format() == "t_pkey"
        && row[1].format() == "t"
        && row[3].format().contains("t_pkey")
        && row[4].format().contains("PRIMARY KEY")));
    assert!(result
        .rows
        .iter()
        .any(|row| row[0].format() == "t_name_idx" && row[4].is_null()));
}

#[test]
fn information_schema_metadata_works() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        "SELECT table_name, column_name, data_type, is_nullable
         FROM information_schema.columns
         WHERE table_name = 't' ORDER BY ordinal_position",
    );
    assert_eq!(result.rows.len(), 3);
    assert_eq!(result.rows[0][0].format(), "t");
    assert_eq!(result.rows[0][1].format(), "id");
    assert_eq!(result.rows[0][2].format(), "bigint");
    assert_eq!(result.rows[0][3].format(), "NO");
    assert_eq!(result.rows[2][3].format(), "YES");

    let tables = exec(
        &db,
        "SELECT table_name, table_type FROM information_schema.tables ORDER BY table_name",
    );
    assert!(
        tables
            .rows
            .iter()
            .any(|row| row[0] == Value::Text("t".into())
                && row[1] == Value::Text("BASE TABLE".into()))
    );
    assert!(tables
        .rows
        .iter()
        .any(|row| row[0] == Value::Text("v".into()) && row[1] == Value::Text("VIEW".into())));
}

#[test]
fn regex_case_and_visitor_functions_work() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        "SELECT CASE relkind WHEN 'r' THEN 'table' WHEN 'v' THEN 'view' ELSE 'other' END
         FROM pg_catalog.pg_class
         WHERE relname OPERATOR(pg_catalog.~) '^(t)$' COLLATE pg_catalog.default
           AND relname !~ '^pg_'",
    );
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][0].format(), "table");
}

#[test]
fn sql_prepare_execute_and_deallocate_works() {
    let (_dir, db) = open();
    let mut session = db.connect();
    session
        .execute("PREPARE p AS SELECT $1::BIGINT AS value", &[])
        .unwrap();
    let result = session.execute("EXECUTE p (42)", &[]).unwrap();
    assert_eq!(result.rows[0][0].format(), "42");
    session.execute("DEALLOCATE p", &[]).unwrap();
    assert_eq!(
        session
            .execute("EXECUTE p (1)", &[])
            .unwrap_err()
            .sqlstate(),
        "26000"
    );
}

#[test]
fn sql_cursors_fetch_move_and_close_work() {
    let (_dir, db) = open();
    setup(&db);
    let mut session = db.connect();
    session
        .execute(
            "INSERT INTO t (id, name) VALUES (1, 'a'), (2, 'b'), (3, 'c')",
            &[],
        )
        .unwrap();
    session.execute("BEGIN", &[]).unwrap();
    session
        .execute("DECLARE c CURSOR FOR SELECT id FROM t ORDER BY id", &[])
        .unwrap();
    let first = session.execute("FETCH 2 FROM c", &[]).unwrap();
    assert_eq!(first.rows.len(), 2);
    assert_eq!(first.rows[0][0].format(), "1");
    let rest = session.execute("FETCH ALL FROM c", &[]).unwrap();
    assert_eq!(rest.rows.len(), 1);
    assert_eq!(rest.rows[0][0].format(), "3");
    let moved = session.execute("MOVE BACKWARD ALL FROM c", &[]).unwrap();
    assert_eq!(moved.affected, 3);
    session.execute("CLOSE c", &[]).unwrap();
    session.execute("COMMIT", &[]).unwrap();
}

#[test]
fn set_show_and_reset_work() {
    let (_dir, db) = open();
    let mut session = db.connect();
    session
        .execute("SET application_name TO 'night-fish'", &[])
        .unwrap();
    let result = session.execute("SHOW application_name", &[]).unwrap();
    assert_eq!(result.rows[0][0].format(), "night-fish");
    session.execute("RESET application_name", &[]).unwrap();
    let result = session.execute("SHOW application_name", &[]).unwrap();
    assert_eq!(result.rows[0][0].format(), "");
}
