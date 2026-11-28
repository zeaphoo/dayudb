use std::process::ExitCode;

use clap::Parser;
use dayudb::{Database, QueryResult, Value};
use rustyline::error::ReadlineError;
use rustyline::DefaultEditor;

#[derive(Debug, Parser)]
#[command(name = "dayudb", about = "dayudb（大鱼数据库）命令行", version)]
struct Cli {
    /// 数据目录
    path: std::path::PathBuf,

    /// 执行一条 SQL 后退出（非交互模式）
    #[arg(short = 'c', long = "command")]
    command: Option<String>,

    /// 逻辑备份：把整个库导出为 SQL 文件
    #[arg(long = "backup", value_name = "FILE")]
    backup: Option<std::path::PathBuf>,

    /// 逻辑恢复：从 SQL 文件还原
    #[arg(long = "restore", value_name = "FILE")]
    restore: Option<std::path::PathBuf>,

    /// 打印变更日志（CDC）
    #[arg(long = "changes")]
    changes: bool,

    /// 只看 CSN 大于该值的变更
    #[arg(long = "since", default_value_t = 0)]
    since: u64,

    /// 最多打印多少条变更
    #[arg(long = "limit", default_value_t = 100)]
    limit: usize,

    /// 打印当前已提交的最大 CSN
    #[arg(long = "csn")]
    csn: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let database = match Database::open(&cli.path) {
        Ok(database) => database,
        Err(error) => {
            eprintln!("ERROR: {error}");
            return ExitCode::FAILURE;
        }
    };

    if cli.csn {
        return match dayudb::current_csn(&database) {
            Ok(csn) => {
                println!("{csn}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if cli.changes {
        return match dayudb::changes(&database, cli.since, cli.limit) {
            Ok(entries) => {
                println!("csn\tseq\tkey\tvalue_len");
                for entry in entries {
                    let key = String::from_utf8_lossy(&entry.key);
                    let value_len = entry
                        .value
                        .as_ref()
                        .map_or("-".to_string(), |v| v.len().to_string());
                    println!("{}\t{}\t{}\t{}", entry.csn, entry.sequence, key, value_len);
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(file) = &cli.backup {
        return match dayudb::dump(&database).and_then(|sql| {
            std::fs::write(file, sql).map_err(|error| {
                dayudb::BackupError::Sql(dayudb::Error::sql(
                    "58030",
                    format!("cannot write {}: {error}", file.display()),
                ))
            })
        }) {
            Ok(()) => {
                eprintln!("backup written to {}", file.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(file) = &cli.restore {
        return match std::fs::read_to_string(file) {
            Ok(sql) => match dayudb::restore(&database, &sql) {
                Ok(()) => {
                    eprintln!("restored from {}", file.display());
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("ERROR: {error}");
                    ExitCode::FAILURE
                }
            },
            Err(error) => {
                eprintln!("ERROR: cannot read {}: {error}", file.display());
                ExitCode::FAILURE
            }
        };
    }

    match cli.command {
        Some(sql) => {
            let mut session = database.connect();
            match session.execute(&sql, &[]) {
                Ok(result) => {
                    print_tsv(&result);
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    print_error(&error);
                    ExitCode::FAILURE
                }
            }
        }
        None => repl(database),
    }
}

fn repl(database: Database) -> ExitCode {
    let mut session = database.connect();
    let mut editor = match DefaultEditor::new() {
        Ok(editor) => editor,
        Err(error) => {
            eprintln!("ERROR: cannot initialize line editor: {error}");
            return ExitCode::FAILURE;
        }
    };

    loop {
        match editor.readline("dayudb> ") {
            Ok(line) => {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if line == "\\q" || line.eq_ignore_ascii_case("quit") {
                    break;
                }
                if line == "\\?" || line == "\\h" {
                    print_help();
                    continue;
                }
                match session.execute(line, &[]) {
                    Ok(result) => print_table(&result),
                    Err(error) => print_error(&error),
                }
                let _ = editor.add_history_entry(line);
            }
            Err(ReadlineError::Interrupted) => continue,
            Err(ReadlineError::Eof) => break,
            Err(error) => {
                eprintln!("ERROR: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

fn print_help() {
    println!("\\q        退出");
    println!("\\?        显示帮助");
    println!("直接输入 SQL 并以分号或回车结束（M0 只支持单条语句）");
}

fn print_error(error: &dayudb::Error) {
    match error.position() {
        Some(position) => eprintln!("ERROR [{}] at byte {}: {error}", error.sqlstate(), position),
        None => eprintln!("ERROR [{}]: {error}", error.sqlstate()),
    }
}

fn format_value(value: &Value) -> String {
    match value {
        Value::Null => "\\N".into(),
        other => other.format(),
    }
}

fn print_tsv(result: &QueryResult) {
    if !result.columns.is_empty() {
        let header: Vec<&str> = result.columns.iter().map(|c| c.name.as_str()).collect();
        println!("{}", header.join("\t"));
    }
    for row in &result.rows {
        let values: Vec<String> = row.iter().map(format_value).collect();
        println!("{}", values.join("\t"));
    }
    if result.affected > 0 {
        println!("({} rows affected)", result.affected);
    }
}

fn print_table(result: &QueryResult) {
    if result.columns.is_empty() {
        if result.affected > 0 {
            println!("({} rows affected)", result.affected);
        }
        return;
    }

    let mut widths: Vec<usize> = result.columns.iter().map(|c| c.name.len()).collect();
    let formatted: Vec<Vec<String>> = result
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|value| match value {
                    Value::Null => "NULL".to_string(),
                    other => other.format(),
                })
                .collect()
        })
        .collect();
    for row in &formatted {
        for (index, value) in row.iter().enumerate() {
            widths[index] = widths[index].max(value.len());
        }
    }

    let header: Vec<String> = result
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| format!("{:width$}", column.name, width = widths[index]))
        .collect();
    println!(" {} ", header.join(" | "));
    let separator: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    println!("-{}-", separator.join("-+-"));
    for row in &formatted {
        let cells: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(index, value)| format!("{:width$}", value, width = widths[index]))
            .collect();
        println!(" {} ", cells.join(" | "));
    }
    println!("({} rows)", result.rows.len());
}
