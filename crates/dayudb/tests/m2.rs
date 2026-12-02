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

fn text(result: &QueryResult, row: usize, column: usize) -> String {
    result.rows[row][column].format()
}

fn setup(db: &Database) {
    exec(db, "CREATE TABLE a (id BIGINT PRIMARY KEY, name TEXT)");
    exec(
        db,
        "CREATE TABLE b (id BIGINT PRIMARY KEY, a_id BIGINT, tag TEXT)",
    );
    exec(
        db,
        "INSERT INTO a VALUES (1, 'one'), (2, 'two'), (3, 'three')",
    );
    exec(
        db,
        "INSERT INTO b VALUES (10, 1, 'x'), (11, 1, 'y'), (12, 2, 'z')",
    );
}

#[test]
fn inner_join_and_aliases() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        "SELECT a.id, a.name, b.tag FROM a JOIN b ON a.id = b.a_id ORDER BY b.id",
    );
    assert_eq!(result.rows.len(), 3);
    assert_eq!(text(&result, 0, 1), "one");
    assert_eq!(text(&result, 2, 2), "z");

    let result = exec(
        &db,
        "SELECT x.id FROM a x, a y WHERE x.id = y.id AND x.id = 2",
    );
    assert_eq!(result.rows.len(), 1);
}

#[test]
fn outer_joins_fill_nulls() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        "SELECT a.id, b.tag FROM a LEFT JOIN b ON a.id = b.a_id ORDER BY a.id, b.tag",
    );
    assert_eq!(result.rows.len(), 4);
    assert_eq!(text(&result, 3, 1), "NULL");

    let result = exec(
        &db,
        "SELECT a.id, b.tag FROM b RIGHT JOIN a ON a.id = b.a_id ORDER BY a.id, b.tag",
    );
    assert_eq!(result.rows.len(), 4);

    let result = exec(&db, "SELECT count(*) FROM a FULL JOIN b ON a.id = b.a_id");
    assert_eq!(result.rows, vec![vec![Value::BigInt(4)]]);

    let result = exec(&db, "SELECT count(*) FROM a CROSS JOIN b");
    assert_eq!(result.rows, vec![vec![Value::BigInt(9)]]);
}

#[test]
fn join_using_outputs_one_column() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE l (id BIGINT PRIMARY KEY, v TEXT)");
    exec(&db, "CREATE TABLE r (id BIGINT PRIMARY KEY, w TEXT)");
    exec(&db, "INSERT INTO l VALUES (1, 'a'), (2, 'b')");
    exec(&db, "INSERT INTO r VALUES (1, 'x'), (3, 'z')");
    let result = exec(&db, "SELECT * FROM l JOIN r USING (id) ORDER BY id");
    assert_eq!(result.columns.len(), 3);
    assert_eq!(result.columns[0].name, "id");
    assert_eq!(result.rows.len(), 1);
}

#[test]
fn aggregates_and_group_by() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(
        &db,
        "SELECT a_id, count(*), sum(id), min(id), max(id) FROM b GROUP BY a_id ORDER BY a_id",
    );
    assert_eq!(result.rows.len(), 2);
    assert_eq!(text(&result, 0, 1), "2");
    assert_eq!(text(&result, 0, 2), "21");

    let result = exec(&db, "SELECT count(*) FROM a");
    assert_eq!(result.rows, vec![vec![Value::BigInt(3)]]);

    let result = exec(&db, "SELECT count(*) FROM a WHERE id > 100");
    assert_eq!(result.rows, vec![vec![Value::BigInt(0)]]);

    let result = exec(&db, "SELECT sum(id) FROM a WHERE id > 100");
    assert_eq!(result.rows, vec![vec![Value::Null]]);

    let result = exec(&db, "SELECT a_id FROM b GROUP BY a_id HAVING count(*) = 2");
    assert_eq!(result.rows, vec![vec![Value::BigInt(1)]]);
}

#[test]
fn distinct_and_order_by_alias() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE t (id BIGINT PRIMARY KEY, v BIGINT)");
    exec(
        &db,
        "INSERT INTO t VALUES (1, 1), (2, 1), (3, NULL), (4, NULL)",
    );
    let result = exec(&db, "SELECT DISTINCT v FROM t ORDER BY v");
    assert_eq!(result.rows.len(), 2);
    // PostgreSQL 默认 ASC 时 NULL 排最后。
    assert_eq!(result.rows[0], vec![Value::BigInt(1)]);
    assert_eq!(result.rows[1], vec![Value::Null]);
    let result = exec(&db, "SELECT v AS x, count(*) FROM t GROUP BY v ORDER BY x");
    assert_eq!(result.rows.len(), 2);
}

#[test]
fn subqueries_scalar_in_exists() {
    let (_dir, db) = open();
    setup(&db);
    let result = exec(&db, "SELECT (SELECT max(id) FROM a)");
    assert_eq!(result.rows, vec![vec![Value::BigInt(3)]]);

    let result = exec(
        &db,
        "SELECT id FROM a WHERE id IN (SELECT a_id FROM b) ORDER BY id",
    );
    assert_eq!(result.rows.len(), 2);

    let result = exec(
        &db,
        "SELECT a.id FROM a WHERE EXISTS (SELECT 1 FROM b WHERE b.a_id = a.id) ORDER BY a.id",
    );
    assert_eq!(result.rows.len(), 2);

    let result = exec(
        &db,
        "SELECT a.id FROM a WHERE NOT EXISTS (SELECT 1 FROM b WHERE b.a_id = a.id) ORDER BY a.id",
    );
    assert_eq!(result.rows, vec![vec![Value::BigInt(3)]]);

    let result = exec(
        &db,
        "SELECT * FROM (SELECT id FROM a WHERE id > 1) s ORDER BY s.id",
    );
    assert_eq!(result.rows.len(), 2);

    let error = db
        .connect()
        .execute("SELECT (SELECT id FROM a)", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "21000");
}

#[test]
fn set_operations() {
    let (_dir, db) = open();
    exec(&db, "CREATE TABLE x (id BIGINT PRIMARY KEY)");
    exec(&db, "CREATE TABLE y (id BIGINT PRIMARY KEY)");
    exec(&db, "INSERT INTO x VALUES (1), (2), (3)");
    exec(&db, "INSERT INTO y VALUES (2), (3), (4)");

    let result = exec(&db, "SELECT id FROM x UNION SELECT id FROM y ORDER BY id");
    assert_eq!(result.rows.len(), 4);

    let result = exec(
        &db,
        "SELECT id FROM x UNION ALL SELECT id FROM y ORDER BY id",
    );
    assert_eq!(result.rows.len(), 6);

    let result = exec(
        &db,
        "SELECT id FROM x INTERSECT SELECT id FROM y ORDER BY id",
    );
    assert_eq!(
        result.rows,
        vec![vec![Value::BigInt(2)], vec![Value::BigInt(3)]]
    );

    let result = exec(&db, "SELECT id FROM x EXCEPT SELECT id FROM y");
    assert_eq!(result.rows, vec![vec![Value::BigInt(1)]]);

    let error = db
        .connect()
        .execute("SELECT id FROM x UNION SELECT id, id FROM y", &[])
        .unwrap_err();
    assert_eq!(error.sqlstate(), "42601");
}

#[test]
fn views() {
    let (_dir, db) = open();
    setup(&db);
    exec(
        &db,
        "CREATE VIEW one AS SELECT id, name FROM a WHERE id = 1",
    );
    let result = exec(&db, "SELECT * FROM one");
    assert_eq!(
        result.rows,
        vec![vec![Value::BigInt(1), Value::Text("one".into())]]
    );

    exec(&db, "CREATE VIEW renamed (x, y) AS SELECT id, name FROM a");
    let result = exec(&db, "SELECT x, y FROM renamed ORDER BY x");
    assert_eq!(result.columns[0].name, "x");
    assert_eq!(result.rows.len(), 3);

    exec(
        &db,
        "CREATE OR REPLACE VIEW one AS SELECT id FROM a WHERE id = 2",
    );
    let result = exec(&db, "SELECT * FROM one");
    assert_eq!(result.rows, vec![vec![Value::BigInt(2)]]);

    exec(&db, "DROP VIEW one");
    let error = db.connect().execute("SELECT * FROM one", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "42P01");
}

#[test]
fn sequences_and_defaults() {
    let (_dir, db) = open();
    exec(&db, "CREATE SEQUENCE s START WITH 10 INCREMENT BY 2");
    let mut session = db.connect();
    let result = session
        .execute("SELECT nextval('s'), nextval('s')", &[])
        .unwrap();
    assert_eq!(
        result.rows,
        vec![vec![Value::BigInt(10), Value::BigInt(12)]]
    );
    let result = session.execute("SELECT currval('s')", &[]).unwrap();
    assert_eq!(result.rows, vec![vec![Value::BigInt(12)]]);

    let mut other = db.connect();
    let error = other.execute("SELECT currval('s')", &[]).unwrap_err();
    assert_eq!(error.sqlstate(), "55000");

    exec(
        &db,
        "CREATE TABLE t (id BIGINT DEFAULT nextval('s') PRIMARY KEY, name TEXT DEFAULT 'fish')",
    );
    exec(&db, "INSERT INTO t (name) VALUES ('a')");
    exec(&db, "INSERT INTO t DEFAULT VALUES");
    let result = exec(&db, "SELECT id, name FROM t ORDER BY id");
    assert_eq!(result.rows.len(), 2);
    assert_eq!(text(&result, 0, 1), "a");
    assert_eq!(text(&result, 1, 1), "fish");
    let first = result.rows[0][0].format();
    let second = result.rows[1][0].format();
    assert_ne!(first, second);
}

#[test]
fn sequence_rollback_does_not_reuse() {
    let (_dir, db) = open();
    exec(&db, "CREATE SEQUENCE s");
    let mut session = db.connect();
    session.execute("BEGIN", &[]).unwrap();
    let first = session.execute("SELECT nextval('s')", &[]).unwrap();
    session.execute("ROLLBACK", &[]).unwrap();
    let second = session.execute("SELECT nextval('s')", &[]).unwrap();
    assert_ne!(first.rows[0][0], second.rows[0][0]);
}

#[test]
fn explain_relational_operators() {
    let (_dir, db) = open();
    setup(&db);
    let plan = exec(&db, "EXPLAIN SELECT * FROM a JOIN b ON a.id = b.a_id");
    let text = plan
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("HashJoin"), "{text}");

    let plan = exec(&db, "EXPLAIN SELECT count(*) FROM a GROUP BY name");
    let text = plan
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("HashAggregate"), "{text}");

    let plan = exec(&db, "EXPLAIN SELECT id FROM a UNION SELECT id FROM b");
    let text = plan
        .rows
        .iter()
        .map(|row| row[0].format())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("SetOp"), "{text}");
}
