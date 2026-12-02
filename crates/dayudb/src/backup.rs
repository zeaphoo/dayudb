//! 逻辑备份与恢复：把整个数据目录导出为一串 SQL，再用同一套 SQL 前端口径还原。
//!
//! 选择逻辑备份（而不是物理文件快照）的理由：当前没有 checkpoint API，
//! 物理快照必须让实例静默；而逻辑备份可在线执行，且产物人可读、可裁剪。
//! 一致性来自「单个读事务」——导出期间看到的是同一快照。

use std::fmt::Write as _;

use std::path::Path;

use dayudb_catalog as catalog;
use dayudb_storage::{Engine, EngineOptions};
use dayudb_storage_fjall::FjallEngine;

use crate::{ColumnType, Database, Value};

/// 备份/恢复错误：SQL 层与 Catalog 层的错误直接透传。
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error(transparent)]
    Sql(#[from] dayudb_sql::Error),
    #[error(transparent)]
    Catalog(#[from] catalog::Error),
    #[error(transparent)]
    Storage(#[from] dayudb_storage::Error),
    #[error("backup format error: {0}")]
    Format(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type BackupResult<T> = std::result::Result<T, BackupError>;

/// 导出为 SQL 文本。
pub fn dump(database: &Database) -> BackupResult<String> {
    let read = database.engine.begin_read()?;
    let mut out = String::new();

    out.push_str("-- dayudb logical dump\n");
    out.push_str("BEGIN;\n");

    let roles = catalog::list_roles(&*read)?;
    for role in roles {
        if role.name == catalog::BOOTSTRAP_USER {
            continue;
        }
        let mut statement = format!("CREATE ROLE {}", quote_ident(&role.name));
        if role.superuser {
            statement.push_str(" SUPERUSER");
        }
        if role.login {
            statement.push_str(" LOGIN");
        }
        statement.push_str(";\n");
        out.push_str(&statement);
    }

    for value in catalog::list_enums(&*read)? {
        let labels = value
            .labels
            .iter()
            .map(|label| format!("'{}'", label.replace('\'', "''")))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "CREATE TYPE {} AS ENUM ({labels});",
            quote_ident(&value.name)
        );
    }
    for domain in catalog::list_domains(&*read)? {
        let mut statement = format!(
            "CREATE DOMAIN {} AS {}",
            quote_ident(&domain.name),
            domain.base.name()
        );
        if domain.not_null {
            statement.push_str(" NOT NULL");
        }
        if let Some(default) = &domain.default {
            let _ = write!(statement, " DEFAULT {default}");
        }
        for check in &domain.checks {
            let _ = write!(statement, " CHECK ({check})");
        }
        statement.push_str(";\n");
        out.push_str(&statement);
    }

    let sequences = catalog::list_sequences(&*read)?;
    for sequence in &sequences {
        let mut statement = format!(
            "CREATE SEQUENCE {} START WITH {} INCREMENT BY {}",
            quote_ident(&sequence.name),
            sequence.start,
            sequence.increment
        );
        let _ = write!(
            statement,
            " MINVALUE {} MAXVALUE {}",
            sequence.min, sequence.max
        );
        if sequence.cycle {
            statement.push_str(" CYCLE");
        }
        statement.push_str(";\n");
        out.push_str(&statement);
    }

    let tables = catalog::list_tables(&*read)?;
    let partition_children = catalog::list_all_partition_children(&*read)?;
    let is_child = |name: &str| partition_children.iter().any(|child| child.child == name);
    for table in tables.iter().filter(|table| !is_child(&table.name)) {
        let mut statement = create_table_statement(table);
        if let Some(key) = catalog::get_partition_key(&*read, &table.name)? {
            let clause = match key.kind {
                catalog::PartitionKind::Range => "RANGE",
                catalog::PartitionKind::List => "LIST",
                catalog::PartitionKind::Hash => "HASH",
            };
            statement = statement.trim_end().trim_end_matches(';').to_string();
            let _ = writeln!(
                statement,
                " PARTITION BY {clause} ({});",
                quote_ident(&key.column)
            );
        }
        out.push_str(&statement);
    }
    // 子分区在父表之后创建（父表必须先存在）。
    for child in &partition_children {
        let clause = if child.is_default {
            "DEFAULT".to_string()
        } else {
            match child.kind {
                catalog::PartitionKind::Range => format!(
                    "FOR VALUES FROM ({}) TO ({})",
                    child.from.as_deref().unwrap_or("MINVALUE"),
                    child.to.as_deref().unwrap_or("MAXVALUE")
                ),
                catalog::PartitionKind::List => {
                    format!("FOR VALUES IN ({})", child.values.join(", "))
                }
                catalog::PartitionKind::Hash => format!(
                    "FOR VALUES WITH (MODULUS {}, REMAINDER {})",
                    child.modulus.unwrap_or(0),
                    child.remainder.unwrap_or(0)
                ),
            }
        };
        let _ = writeln!(
            out,
            "CREATE TABLE {} PARTITION OF {} {clause};",
            quote_ident(&child.child),
            quote_ident(&child.parent)
        );
    }
    for table in &tables {
        if table.owner != catalog::BOOTSTRAP_USER {
            let _ = writeln!(
                out,
                "ALTER TABLE {} OWNER TO {};",
                quote_ident(&table.name),
                quote_ident(&table.owner)
            );
        }
        if table.row_security {
            let _ = writeln!(
                out,
                "ALTER TABLE {} ENABLE ROW LEVEL SECURITY;",
                quote_ident(&table.name)
            );
        }
        if table.force_row_security {
            let _ = writeln!(
                out,
                "ALTER TABLE {} FORCE ROW LEVEL SECURITY;",
                quote_ident(&table.name)
            );
        }
        for policy in &table.policies {
            out.push_str(&create_policy_statement(table, policy));
        }
    }

    // 数据：按主键顺序导出，保证同一份数据的 dump 稳定可比。
    let mut session = database.connect();
    for table in tables.iter().filter(|table| !is_child(&table.name)) {
        let columns = table
            .columns
            .iter()
            .map(|column| quote_ident(&column.name))
            .collect::<Vec<_>>()
            .join(", ");
        let order = table
            .primary_key
            .iter()
            .map(|name| quote_ident(name))
            .collect::<Vec<_>>()
            .join(", ");
        let mut sql = format!("SELECT {columns} FROM {}", quote_ident(&table.name));
        if !order.is_empty() {
            let _ = write!(sql, " ORDER BY {order}");
        }
        let result = session.execute(&sql, &[])?;
        for row in &result.rows {
            let mut values = Vec::with_capacity(row.len());
            for (value, column) in row.iter().zip(&table.columns) {
                values.push(sql_literal(value, column.ty));
            }
            let _ = writeln!(
                out,
                "INSERT INTO {} ({columns}) VALUES ({});",
                quote_ident(&table.name),
                values.join(", ")
            );
        }
    }

    for index in catalog::list_indexes(&*read, None)? {
        let columns = index
            .columns
            .iter()
            .map(|column| {
                let mut text = quote_ident(&column.name);
                if column.desc {
                    text.push_str(" DESC");
                }
                text
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "CREATE {}INDEX {} ON {} ({});",
            if index.unique { "UNIQUE " } else { "" },
            quote_ident(&index.name),
            quote_ident(&index.table),
            columns
        );
    }

    // 外键放在数据与索引之后，避免还原时的建表顺序依赖。
    for table in &tables {
        for foreign_key in &table.foreign_keys {
            let columns = foreign_key
                .columns
                .iter()
                .map(|column| quote_ident(column))
                .collect::<Vec<_>>()
                .join(", ");
            let referenced = foreign_key
                .referenced_columns
                .iter()
                .map(|column| quote_ident(column))
                .collect::<Vec<_>>()
                .join(", ");
            let mut statement = format!(
                "ALTER TABLE {} ADD CONSTRAINT {} FOREIGN KEY ({columns}) REFERENCES {} ({referenced})",
                quote_ident(&table.name),
                quote_ident(&foreign_key.name),
                quote_ident(&foreign_key.referenced_table)
            );
            if foreign_key.on_delete != catalog::ReferentialAction::NoAction {
                let _ = write!(statement, " ON DELETE {}", foreign_key.on_delete.name());
            }
            if foreign_key.on_update != catalog::ReferentialAction::NoAction {
                let _ = write!(statement, " ON UPDATE {}", foreign_key.on_update.name());
            }
            statement.push_str(";\n");
            out.push_str(&statement);
        }
    }

    // `setval` 的语义是「上一次取到的值」，因此未调用过的序列要回退一个增量，
    // 才能让恢复后的下一次 nextval 与导出前一致。
    for sequence in &sequences {
        let anchor = if sequence.called {
            sequence.current
        } else {
            sequence.start - sequence.increment
        };
        let _ = writeln!(out, "SELECT setval('{}', {});", sequence.name, anchor);
    }

    for view in catalog::list_views(&*read)? {
        let _ = writeln!(
            out,
            "CREATE VIEW {} AS {};",
            quote_ident(&view.name),
            view.sql
        );
    }

    for grant in catalog::list_grants(&*read, None)? {
        let privileges = grant
            .privileges
            .iter()
            .map(|privilege| privilege.name())
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "GRANT {privileges} ON {} TO {};",
            quote_ident(&grant.table),
            quote_ident(&grant.grantee)
        );
    }

    out.push_str("COMMIT;\n");
    Ok(out)
}

/// 从 SQL 文本恢复；整份脚本在单个事务内执行，失败即整体回滚。
pub fn restore(database: &Database, sql: &str) -> BackupResult<()> {
    let mut session = database.connect();
    session.execute("BEGIN", &[])?;
    // 序列的 nextval/setval 走独立的写事务，必须放在主事务提交之后再执行。
    let mut deferred = Vec::new();
    for statement in split_statements(sql) {
        let statement = statement.trim();
        if statement.is_empty() || is_transaction_control(statement) {
            continue;
        }
        if statement_body(statement)
            .to_ascii_uppercase()
            .starts_with("SELECT SETVAL")
        {
            deferred.push(statement.to_string());
            continue;
        }
        if let Err(error) = session.execute(statement, &[]) {
            let _ = session.execute("ROLLBACK", &[]);
            return Err(dayudb_sql::Error::sql(
                "XX000",
                format!("restore failed: {error}\nstatement: {statement}"),
            )
            .into());
        }
    }
    session.execute("COMMIT", &[])?;
    for statement in deferred {
        session.execute(&statement, &[])?;
    }
    Ok(())
}

/// 去掉前置注释后的语句正文。
fn statement_body(statement: &str) -> String {
    statement
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("--"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 恢复脚本自己包了事务，脚本里的 `BEGIN`/`COMMIT` 要被忽略。
fn is_transaction_control(statement: &str) -> bool {
    let body = statement_body(statement);
    let body = body.trim_end_matches(';').trim().to_ascii_uppercase();
    body == "BEGIN"
        || body == "BEGIN TRANSACTION"
        || body == "BEGIN WORK"
        || body == "START TRANSACTION"
        || body == "COMMIT"
        || body == "COMMIT WORK"
}

fn create_table_statement(table: &catalog::Table) -> String {
    let mut columns = Vec::new();
    for column in &table.columns {
        let type_text = column
            .type_ref
            .as_deref()
            .map_or_else(|| column.ty.name(), crate::quote_type_name);
        let mut text = format!("{} {type_text}", quote_ident(&column.name));
        if column.not_null {
            text.push_str(" NOT NULL");
        }
        if let Some(default) = &column.default {
            let _ = write!(text, " DEFAULT {default}");
        }
        columns.push(text);
    }
    if !table.primary_key.is_empty() {
        let keys = table
            .primary_key
            .iter()
            .map(|name| quote_ident(name))
            .collect::<Vec<_>>()
            .join(", ");
        columns.push(format!("PRIMARY KEY ({keys})"));
    }
    for constraint in &table.unique_constraints {
        let keys = constraint
            .columns
            .iter()
            .map(|name| quote_ident(name))
            .collect::<Vec<_>>()
            .join(", ");
        columns.push(format!(
            "CONSTRAINT {} UNIQUE ({keys})",
            quote_ident(&constraint.name)
        ));
    }
    for check in &table.checks {
        columns.push(format!(
            "CONSTRAINT {} CHECK ({})",
            quote_ident(&check.name),
            check.expression
        ));
    }
    format!(
        "CREATE TABLE {} (\n    {}\n);\n",
        quote_ident(&table.name),
        columns.join(",\n    ")
    )
}

fn create_policy_statement(table: &catalog::Table, policy: &catalog::Policy) -> String {
    let mut statement = format!(
        "CREATE POLICY {} ON {}",
        quote_ident(&policy.name),
        quote_ident(&table.name)
    );
    if !policy.permissive {
        statement.push_str(" AS RESTRICTIVE");
    }
    if policy.command != catalog::PolicyCommand::All {
        let _ = write!(statement, " FOR {}", policy.command.name());
    }
    if !policy.roles.is_empty() {
        let roles = policy
            .roles
            .iter()
            .map(|role| quote_ident(role))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(statement, " TO {roles}");
    }
    if let Some(using) = &policy.using {
        let _ = write!(statement, " USING ({using})");
    }
    if let Some(check) = &policy.check {
        let _ = write!(statement, " WITH CHECK ({check})");
    }
    statement.push_str(";\n");
    statement
}

fn quote_ident(name: &str) -> String {
    if !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
        && !name.starts_with(|ch: char| ch.is_ascii_digit())
    {
        return name.to_string();
    }
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn sql_literal(value: &Value, ty: ColumnType) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        Value::Boolean(value) => if *value { "TRUE" } else { "FALSE" }.to_string(),
        Value::BigInt(value) => value.to_string(),
        Value::Double(value) => format!("{value:?}"),
        Value::Numeric(value) => value.to_string(),
        Value::Text(value) => format!("'{}'", value.replace('\'', "''")),
        _ => match ty {
            ColumnType::Bytea => match value {
                Value::Bytea(bytes) => {
                    let mut text = String::from("'\\x");
                    for byte in bytes {
                        let _ = write!(text, "{byte:02x}");
                    }
                    text.push('\'');
                    text
                }
                other => format!("'{}'", other.format().replace('\'', "''")),
            },
            ColumnType::Date
            | ColumnType::Time
            | ColumnType::Timestamp
            | ColumnType::TimestampTz
            | ColumnType::Interval => format!("'{}'", value.format().replace('\'', "''")),
            _ => format!("'{}'", value.format().replace('\'', "''")),
        },
    }
}

/// 按分号切分 SQL，跳过字符串、注释与美元引号。
fn split_statements(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut statements = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' => {
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\'' {
                        if bytes.get(index + 1) == Some(&b'\'') {
                            index += 2;
                            continue;
                        }
                        break;
                    }
                    index += 1;
                }
            }
            b'"' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'"' {
                    index += 1;
                }
            }
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index += 2;
                continue;
            }
            b'$' => {
                // 美元引号：$tag$ ... $tag$
                let mut end = index + 1;
                while end < bytes.len() && bytes[end] != b'$' {
                    end += 1;
                }
                if end < bytes.len() {
                    let tag = &sql[index..=end];
                    if let Some(offset) = sql[end + 1..].find(tag) {
                        index = end + 1 + offset + tag.len();
                        continue;
                    }
                }
            }
            b';' => {
                statements.push(sql[start..=index].to_string());
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    if start < sql.len() {
        statements.push(sql[start..].to_string());
    }
    statements
}

/// 读取变更日志（CSN 大于 `since_csn` 的条目）。
pub fn changes(
    database: &Database,
    since_csn: u64,
    limit: usize,
) -> BackupResult<Vec<catalog::ChangeEntry>> {
    let read = database.engine.begin_read()?;
    Ok(catalog::list_changes(&*read, since_csn, limit)?)
}

/// 当前已提交的最大 CSN；物理备份时记录它即可作为重放起点。
pub fn current_csn(database: &Database) -> BackupResult<u64> {
    let read = database.engine.begin_read()?;
    Ok(catalog::read_csn(&*read))
}

/// 删除 CSN 小于 `before_csn` 的变更日志；返回删除条数。
pub fn prune_changes(database: &Database, before_csn: u64) -> BackupResult<u64> {
    let mut write = database.engine.begin_write()?;
    let removed = catalog::prune_changes(&mut *write, before_csn)?;
    write.commit()?;
    Ok(removed)
}

/// 把变更日志按顺序重放到当前库（用于 PITR：物理基线 + 变更重放）。
pub fn apply_changes(database: &Database, entries: &[catalog::ChangeEntry]) -> BackupResult<()> {
    let mut write = database.engine.begin_write()?;
    for entry in entries {
        match &entry.value {
            Some(value) => write.set(&entry.key, value)?,
            None => write.delete(&entry.key)?,
        }
    }
    write.commit()?;
    Ok(())
}

// ---------------------------------------------------------------------------
// KV 级物理快照（在线，单读快照）与变更导出/重放
// ---------------------------------------------------------------------------

pub use dayudb_sql::snapshot::{ChangesInfo, SnapshotInfo};

/// 在线导出 KV 快照（服务端可用 SQL `BACKUP SNAPSHOT TO '...'`；CLI 在实例关闭时使用）。
pub fn physical_backup(database: &Database, path: &Path) -> BackupResult<SnapshotInfo> {
    Ok(dayudb_sql::snapshot::backup(&*database.engine, path)?)
}

/// 只校验快照文件。
pub fn verify_backup(path: &Path) -> BackupResult<SnapshotInfo> {
    Ok(dayudb_sql::snapshot::verify(path)?)
}

/// 把快照恢复到空目录：先写临时目录，成功后原子改名。
pub fn physical_restore(target: &Path, path: &Path) -> BackupResult<SnapshotInfo> {
    if target.exists() {
        if !target.is_dir() {
            return Err(BackupError::Format(format!(
                "target {} is not a directory",
                target.display()
            )));
        }
        if std::fs::read_dir(target)?.next().is_some() {
            return Err(BackupError::Format(format!(
                "target {} is not empty",
                target.display()
            )));
        }
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data");
    let temporary = target.with_file_name(format!("{name}.restore-{}", std::process::id()));
    if temporary.exists() {
        std::fs::remove_dir_all(&temporary)?;
    }
    let engine = FjallEngine::open(&temporary, EngineOptions::default())?;
    let restored = dayudb_sql::snapshot::restore_into(&engine as &dyn Engine, path);
    drop(engine);
    match restored {
        Ok(info) => {
            if target.exists() {
                std::fs::remove_dir_all(target)?;
            }
            std::fs::rename(&temporary, target)?;
            Ok(info)
        }
        Err(error) => {
            let _ = std::fs::remove_dir_all(&temporary);
            Err(BackupError::Sql(error))
        }
    }
}

/// 导出 CSN 大于 `since_csn` 的变更。
pub fn export_changes(
    database: &Database,
    path: &Path,
    since_csn: u64,
    to_csn: u64,
) -> BackupResult<ChangesInfo> {
    Ok(dayudb_sql::snapshot::export_changes(
        &*database.engine,
        path,
        since_csn,
        to_csn,
    )?)
}

/// 重放变更文件；返回实际写入条数。
pub fn replay_changes(database: &Database, path: &Path, to_csn: u64) -> BackupResult<u64> {
    Ok(dayudb_sql::snapshot::replay_changes(
        &*database.engine,
        path,
        to_csn,
    )?)
}
