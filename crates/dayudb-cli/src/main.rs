use std::process::ExitCode;

use clap::Parser;
use dayudb::{AuditMode, Database, Durability, Options, QueryResult, Value};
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

    /// 清理变更日志：删除 CSN 小于 --before 的条目
    #[arg(long = "prune-changes")]
    prune_changes: bool,

    /// `--prune-changes` 的 CSN 下界（必须大于 0）
    #[arg(long = "before", default_value_t = 0)]
    before: u64,

    /// 持久化强度：sync（默认，提交后 fsync）或 buffered（性能优先，掉电可能丢失最近提交）
    #[arg(long = "durability", default_value = "sync")]
    durability: String,

    /// 审计模式：off（默认）、ddl、all
    #[arg(long = "audit-mode", default_value = "off")]
    audit_mode: String,

    /// 列出审计事件（TSV）
    #[arg(long = "audit")]
    audit: bool,

    /// 审计事件时间下界（RFC3339）
    #[arg(long = "audit-since")]
    audit_since: Option<String>,

    /// 审计事件数量上限
    #[arg(long = "audit-limit", default_value_t = 100)]
    audit_limit: usize,

    /// 删除早于 --audit-before 的审计事件
    #[arg(long = "prune-audit")]
    prune_audit: bool,

    /// 审计清理时间上界（RFC3339）
    #[arg(long = "audit-before")]
    audit_before: Option<String>,

    /// 校验审计哈希链
    #[arg(long = "verify-audit")]
    verify_audit: bool,

    /// KV 级物理快照：在线导出（服务端运行中请用 SQL `BACKUP SNAPSHOT TO '...'`）
    #[arg(long = "physical-backup", value_name = "FILE")]
    physical_backup: Option<std::path::PathBuf>,

    /// 从 KV 快照恢复到数据目录（目录必须为空）
    #[arg(long = "physical-restore", value_name = "FILE")]
    physical_restore: Option<std::path::PathBuf>,

    /// 校验 KV 快照文件
    #[arg(long = "verify-backup", value_name = "FILE")]
    verify_backup: Option<std::path::PathBuf>,

    /// 导出变更日志到文件（配合 --since / --to-csn）
    #[arg(long = "export-changes", value_name = "FILE")]
    export_changes: Option<std::path::PathBuf>,

    /// 重放到指定 CSN（0 表示全部）
    #[arg(long = "to-csn", default_value_t = 0)]
    to_csn: u64,

    /// 重放变更文件
    #[arg(long = "replay-changes", value_name = "FILE")]
    replay_changes: Option<std::path::PathBuf>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(file) = &cli.verify_backup {
        return match dayudb::verify_backup(file) {
            Ok(info) => {
                println!("ok\t{}\t{}", info.base_csn, info.entries);
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(file) = &cli.physical_restore {
        return match dayudb::physical_restore(&cli.path, file) {
            Ok(info) => {
                println!("restored\t{}\t{}", info.base_csn, info.entries);
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    let durability = match cli.durability.as_str() {
        "sync" => Durability::Sync,
        "buffered" => Durability::Buffered,
        other => {
            eprintln!("ERROR: unknown durability `{other}` (expected sync or buffered)");
            return ExitCode::FAILURE;
        }
    };
    let audit = match AuditMode::parse(&cli.audit_mode) {
        Some(mode) => mode,
        None => {
            eprintln!(
                "ERROR: unknown audit mode `{}` (expected off, ddl or all)",
                cli.audit_mode
            );
            return ExitCode::FAILURE;
        }
    };
    let database = match Database::open_with(
        &cli.path,
        Options {
            durability,
            max_txn_age: Some(std::time::Duration::from_secs(300)),
            audit,
        },
    ) {
        Ok(database) => database,
        Err(error) => {
            eprintln!("ERROR: {error}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(file) = &cli.physical_backup {
        return match dayudb::physical_backup(&database, file) {
            Ok(info) => {
                println!("{}\t{}", info.base_csn, info.entries);
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(file) = &cli.export_changes {
        return match dayudb::export_changes(&database, file, cli.since, cli.to_csn) {
            Ok(info) => {
                println!("{}\t{}", info.since_csn, info.entries);
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(file) = &cli.replay_changes {
        return match dayudb::replay_changes(&database, file, cli.to_csn) {
            Ok(entries) => {
                println!("{entries}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if cli.verify_audit {
        return match database.verify_audit() {
            Ok(verification) if verification.valid => {
                println!("ok\t{}", verification.events);
                ExitCode::SUCCESS
            }
            Ok(verification) => {
                eprintln!(
                    "ERROR: audit chain invalid: {}",
                    verification.problem.unwrap_or_else(|| "unknown".into())
                );
                ExitCode::FAILURE
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if cli.prune_audit {
        let Some(before) = &cli.audit_before else {
            eprintln!("ERROR: --prune-audit requires --audit-before <RFC3339>");
            return ExitCode::FAILURE;
        };
        let before_micros = match dayudb::parse_audit_time(before) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("ERROR: {error}");
                return ExitCode::FAILURE;
            }
        };
        return match database.prune_audit(before_micros) {
            Ok(removed) => {
                println!("{removed}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

    if cli.audit {
        let since = match &cli.audit_since {
            Some(text) => match dayudb::parse_audit_time(text) {
                Ok(value) => Some(value),
                Err(error) => {
                    eprintln!("ERROR: {error}");
                    return ExitCode::FAILURE;
                }
            },
            None => None,
        };
        return match database.audit_events(since, cli.audit_limit) {
            Ok(events) => {
                println!("ts\tuser\tpid\taction\tsqlstate\taffected\tduration_us\tcsn\tclient\tapplication\tstatement");
                for event in events {
                    println!(
                        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                        dayudb::format_audit_time(event.ts_micros),
                        tsv(&event.user),
                        event.pid,
                        tsv(&event.action),
                        event.sqlstate.as_deref().map(tsv).unwrap_or_default(),
                        event.affected,
                        event.duration_us,
                        event.csn,
                        event.client.as_deref().map(tsv).unwrap_or_default(),
                        event.application.as_deref().map(tsv).unwrap_or_default(),
                        tsv(&event.statement),
                    );
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ERROR: {error}");
                ExitCode::FAILURE
            }
        };
    }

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

    if cli.prune_changes {
        if cli.before == 0 {
            eprintln!("ERROR: --prune-changes requires --before N (N > 0)");
            return ExitCode::FAILURE;
        }
        return match dayudb::prune_changes(&database, cli.before) {
            Ok(removed) => {
                println!("{removed}");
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

fn tsv(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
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
