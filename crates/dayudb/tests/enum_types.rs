//! 枚举的排序语义与 `ALTER TYPE ... ADD/RENAME VALUE`；域约束的行为钉住。
//!
//! 设计见 `openspec/changes/2026-12-11-enum-order/design.md`。

use dayudb::{AuditMode, Database, Durability, Options, Session};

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

fn rows(session: &mut Session, sql: &str) -> Vec<Vec<String>> {
    session
        .query(sql, &[])
        .unwrap()
        .rows
        .iter()
        .map(|row| row.iter().map(dayudb::Value::format).collect())
        .collect()
}

fn column(session: &mut Session, sql: &str, index: usize) -> Vec<String> {
    rows(session, sql)
        .into_iter()
        .map(|row| row[index].clone())
        .collect()
}

fn code(session: &mut Session, sql: &str) -> String {
    session
        .execute(sql, &[])
        .err()
        .map(|error| error.sqlstate().to_string())
        .unwrap_or_default()
}

fn setup() -> (tempfile::TempDir, Database, Session) {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TYPE mood AS ENUM ('zebra', 'apple', 'mango')", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE t (id BIGINT PRIMARY KEY, m mood, v TEXT)",
            &[],
        )
        .unwrap();
    session
        .execute(
            "INSERT INTO t VALUES (1,'zebra','a'),(2,'apple','b'),(3,'mango','c'),(4,NULL,'d')",
            &[],
        )
        .unwrap();
    (dir, database, session)
}

#[test]
fn order_by_uses_enum_definition_order() {
    let (_dir, _database, mut session) = setup();
    // 定义顺序是 zebra, apple, mango（字典序为 apple, mango, zebra）。
    assert_eq!(
        column(&mut session, "SELECT m FROM t ORDER BY m", 0),
        ["zebra", "apple", "mango", "NULL"]
    );
    assert_eq!(
        column(&mut session, "SELECT m FROM t ORDER BY m DESC", 0),
        ["NULL", "mango", "apple", "zebra"]
    );
    assert_eq!(
        column(&mut session, "SELECT m FROM t ORDER BY m NULLS FIRST", 0),
        ["NULL", "zebra", "apple", "mango"]
    );
    // 与其它列组合排序。
    assert_eq!(
        column(
            &mut session,
            "SELECT id FROM t ORDER BY m DESC NULLS LAST, id",
            0
        ),
        ["3", "2", "1", "4"]
    );
}

#[test]
fn comparisons_use_enum_definition_order() {
    let (_dir, _database, mut session) = setup();
    assert_eq!(
        column(
            &mut session,
            "SELECT id FROM t WHERE m > 'zebra' ORDER BY id",
            0
        ),
        ["2", "3"]
    );
    assert_eq!(
        column(
            &mut session,
            "SELECT id FROM t WHERE m < 'apple' ORDER BY id",
            0
        ),
        ["1"]
    );
    assert_eq!(
        column(
            &mut session,
            "SELECT id FROM t WHERE m >= 'mango' ORDER BY id",
            0
        ),
        ["3"]
    );
    // 等值仍是成员判断。
    assert_eq!(
        column(
            &mut session,
            "SELECT id FROM t WHERE m = 'apple' ORDER BY id",
            0
        ),
        ["2"]
    );
}

#[test]
fn alter_type_add_value_positions_and_errors() {
    let (_dir, _database, mut session) = setup();
    // 追加到末尾。
    session
        .execute("ALTER TYPE mood ADD VALUE 'kiwi'", &[])
        .unwrap();
    assert_eq!(
        rows(
            &mut session,
            "SELECT enumlabel FROM pg_enum ORDER BY enumsortorder"
        ),
        vec![vec!["zebra"], vec!["apple"], vec!["mango"], vec!["kiwi"],]
    );
    // BEFORE / AFTER。
    session
        .execute("ALTER TYPE mood ADD VALUE 'aaa' BEFORE 'zebra'", &[])
        .unwrap();
    session
        .execute("ALTER TYPE mood ADD VALUE 'zzz' AFTER 'kiwi'", &[])
        .unwrap();
    assert_eq!(
        column(
            &mut session,
            "SELECT enumlabel FROM pg_enum ORDER BY enumsortorder",
            0
        ),
        ["aaa", "zebra", "apple", "mango", "kiwi", "zzz"]
    );
    // `IF NOT EXISTS` 静默，重复值报 42710，锚点不存在 42704。
    session
        .execute("ALTER TYPE mood ADD VALUE IF NOT EXISTS 'apple'", &[])
        .unwrap();
    assert_eq!(
        code(&mut session, "ALTER TYPE mood ADD VALUE 'apple'"),
        "42710"
    );
    assert_eq!(
        code(&mut session, "ALTER TYPE mood ADD VALUE 'x' AFTER 'nope'"),
        "42704"
    );
    assert_eq!(
        code(&mut session, "ALTER TYPE missing ADD VALUE 'x'"),
        "42704"
    );
    // 新标签可以立即写入，并按新顺序排序。
    session
        .execute("INSERT INTO t VALUES (5,'aaa','e')", &[])
        .unwrap();
    assert_eq!(
        column(&mut session, "SELECT m FROM t WHERE id = 5 ORDER BY m", 0),
        ["aaa"]
    );
}

#[test]
fn alter_type_rename_value_updates_order_and_validation() {
    let (_dir, _database, mut session) = setup();
    session
        .execute("ALTER TYPE mood RENAME VALUE 'mango' TO 'melon'", &[])
        .unwrap();
    // 顺序不变，标签改名。
    assert_eq!(
        column(
            &mut session,
            "SELECT enumlabel FROM pg_enum ORDER BY enumsortorder",
            0
        ),
        ["zebra", "apple", "melon"]
    );
    // 新标签可写入，旧标签被拒绝。
    session
        .execute("INSERT INTO t VALUES (5,'melon','e')", &[])
        .unwrap();
    assert_eq!(
        code(&mut session, "INSERT INTO t VALUES (6,'mango','f')"),
        "22P02"
    );
    assert_eq!(
        code(&mut session, "ALTER TYPE mood RENAME VALUE 'nope' TO 'x'"),
        "42704"
    );
    assert_eq!(
        code(
            &mut session,
            "ALTER TYPE mood RENAME VALUE 'zebra' TO 'apple'"
        ),
        "42710"
    );
}

#[test]
fn enum_ordering_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let database = Database::open_with(
            dir.path(),
            Options {
                durability: Durability::Sync,
                max_txn_age: None,
                audit: AuditMode::Off,
            },
        )
        .unwrap();
        let mut session = database.connect();
        session
            .execute("CREATE TYPE grade AS ENUM ('c', 'b', 'a')", &[])
            .unwrap();
        session
            .execute("CREATE TABLE g (id BIGINT PRIMARY KEY, v grade)", &[])
            .unwrap();
        session
            .execute("INSERT INTO g VALUES (1,'c'),(2,'b'),(3,'a')", &[])
            .unwrap();
    }
    let database = Database::open_with(
        dir.path(),
        Options {
            durability: Durability::Sync,
            max_txn_age: None,
            audit: AuditMode::Off,
        },
    )
    .unwrap();
    let mut session = database.connect();
    assert_eq!(
        column(&mut session, "SELECT v FROM g ORDER BY v", 0),
        ["c", "b", "a"]
    );
}

#[test]
fn domain_constraints_are_enforced() {
    let (_dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE DOMAIN positive AS BIGINT CHECK (VALUE > 0)", &[])
        .unwrap();
    session
        .execute("CREATE DOMAIN code AS TEXT NOT NULL DEFAULT 'n/a'", &[])
        .unwrap();
    session
        .execute("CREATE DOMAIN strict AS TEXT NOT NULL", &[])
        .unwrap();
    session
        .execute(
            "CREATE TABLE d (id BIGINT PRIMARY KEY, n positive, c code, s strict)",
            &[],
        )
        .unwrap();
    // 域 CHECK 生效。
    assert_eq!(
        code(&mut session, "INSERT INTO d VALUES (1, -5, 'x', 'y')"),
        "23514"
    );
    // 域 NOT NULL 生效（没有默认值时不能省略/写 NULL）。
    assert_eq!(
        code(&mut session, "INSERT INTO d (id, n) VALUES (2, 10)"),
        "23502"
    );
    // 域 DEFAULT 生效。
    session
        .execute("INSERT INTO d (id, n, s) VALUES (3, 10, 'ok')", &[])
        .unwrap();
    assert_eq!(
        rows(&mut session, "SELECT n, c, s FROM d WHERE id = 3"),
        vec![vec!["10", "n/a", "ok"]]
    );
    // 目录投影仍是域类型。
    assert_eq!(
        rows(
            &mut session,
            "SELECT udt_name FROM information_schema.columns WHERE table_name = 'd' AND column_name = 'n'"
        ),
        vec![vec!["positive"]]
    );
}
