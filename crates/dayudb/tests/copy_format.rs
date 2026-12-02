//! `COPY` 格式：文本与 CSV（文件形式；STDIN/STDOUT 见 `scripts/compat` 的 psql 用例）。
//!
//! 规则见 `crates/dayudb-sql/src/copy.rs` 与 `openspec/changes/2026-12-07-copy-csv/`。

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

fn error_code(session: &mut Session, sql: &str) -> String {
    session
        .execute(sql, &[])
        .err()
        .map(|error| error.sqlstate().to_string())
        .unwrap_or_default()
}

#[test]
fn csv_file_roundtrip_with_header_and_quotes() {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute(
            "CREATE TABLE c (id BIGINT PRIMARY KEY, name TEXT, note TEXT)",
            &[],
        )
        .unwrap();
    let input = dir.path().join("in.csv");
    std::fs::write(
        &input,
        "id,name,note\n1,\"a,b\",\"line1\nline2\"\n2,plain,\n3,\"say \"\"hi\"\"\",NULL\n",
    )
    .unwrap();

    session
        .execute(
            &format!(
                "COPY c FROM '{}' WITH (FORMAT csv, HEADER)",
                input.display()
            ),
            &[],
        )
        .unwrap();
    assert_eq!(
        rows(&mut session, "SELECT id, name, note FROM c ORDER BY id"),
        vec![
            vec!["1", "a,b", "line1\nline2"],
            vec!["2", "plain", "NULL"],
            vec!["3", "say \"hi\"", "NULL"],
        ]
    );

    // 导出：表头 + 必要的最小引号；NULL 输出为空字段。
    let output = dir.path().join("out.csv");
    session
        .execute(
            &format!("COPY c TO '{}' WITH (FORMAT csv, HEADER)", output.display()),
            &[],
        )
        .unwrap();
    let text = std::fs::read_to_string(&output).unwrap();
    assert_eq!(
        text,
        "id,name,note\n1,\"a,b\",\"line1\nline2\"\n2,plain,\n3,\"say \"\"hi\"\"\",NULL\n"
    );
}

#[test]
fn csv_null_option_and_legacy_syntax() {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE c (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    let input = dir.path().join("in.csv");
    // 显式 NULL 标记：空字段是空串，`NULL` 才是 NULL。
    std::fs::write(&input, "1,\n2,NULL\n").unwrap();
    session
        .execute(
            &format!(
                "COPY c FROM '{}' WITH (FORMAT csv, NULL 'NULL')",
                input.display()
            ),
            &[],
        )
        .unwrap();
    assert_eq!(
        rows(&mut session, "SELECT id, v FROM c ORDER BY id"),
        vec![vec!["1", ""], vec!["2", "NULL"]]
    );

    // 旧式语法：`COPY ... CSV HEADER`。
    let output = dir.path().join("out.csv");
    session
        .execute(&format!("COPY c TO '{}' CSV HEADER", output.display()), &[])
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        "id,v\n1,\"\"\n2,\n"
    );
}

#[test]
fn text_format_is_unchanged() {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE c (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    session
        .execute(
            "INSERT INTO c VALUES (1, 'a\tb'), (2, NULL), (3, 'back\\slash')",
            &[],
        )
        .unwrap();
    let output = dir.path().join("out.txt");
    session
        .execute(&format!("COPY c TO '{}'", output.display()), &[])
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        "1\ta\\tb\n2\t\\N\n3\tback\\\\slash\n"
    );
    // 导回同一张表的副本。
    session
        .execute("CREATE TABLE copy2 (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    session
        .execute(&format!("COPY copy2 FROM '{}'", output.display()), &[])
        .unwrap();
    assert_eq!(
        rows(&mut session, "SELECT id, v FROM copy2 ORDER BY id"),
        vec![
            vec!["1", "a\tb"],
            vec!["2", "NULL"],
            vec!["3", "back\\slash"],
        ]
    );
}

#[test]
fn copy_errors_are_explicit() {
    let (dir, database) = open();
    let mut session = database.connect();
    session
        .execute("CREATE TABLE c (id BIGINT PRIMARY KEY, v TEXT)", &[])
        .unwrap();
    let input = dir.path().join("in.csv");
    std::fs::write(&input, "1,2,3\n").unwrap();

    // 列数不匹配
    assert_eq!(
        error_code(
            &mut session,
            &format!("COPY c FROM '{}' WITH (FORMAT csv)", input.display())
        ),
        "22P04"
    );
    // 不支持的格式/选项
    assert_eq!(
        error_code(
            &mut session,
            &format!("COPY c FROM '{}' WITH (FORMAT binary)", input.display())
        ),
        "0A000"
    );
    assert_eq!(
        error_code(
            &mut session,
            &format!("COPY c FROM '{}' WITH (FORCE_QUOTE *)", input.display())
        ),
        "0A000"
    );
    // 未加引号的引号字段（解析失败）
    std::fs::write(dir.path().join("bad.csv"), "1,\"unterminated\n").unwrap();
    assert_eq!(
        error_code(
            &mut session,
            &format!(
                "COPY c FROM '{}' WITH (FORMAT csv)",
                dir.path().join("bad.csv").display()
            )
        ),
        "22P04"
    );
}
