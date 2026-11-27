//! dayudb 的 SQL 前端与执行器。

pub mod ast;
mod catalog_views;
mod exec;
pub mod lexer;
pub mod parser;
mod txn;
pub mod value;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dayudb_catalog::{ColumnType, Error as CatalogError};
use dayudb_storage::{Engine, Error as StorageError, WriteTransaction};

pub use txn::LockManager;
pub use value::Value;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{message}")]
    Sql {
        sqlstate: String,
        message: String,
        position: Option<usize>,
    },
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Encoding(#[from] dayudb_encoding::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    #[must_use]
    pub fn sql(state: &'static str, message: impl Into<String>) -> Self {
        Error::Sql {
            sqlstate: state.into(),
            message: message.into(),
            position: None,
        }
    }

    #[must_use]
    pub fn at(state: &'static str, message: impl Into<String>, position: usize) -> Self {
        Error::Sql {
            sqlstate: state.into(),
            message: message.into(),
            position: Some(position),
        }
    }

    #[must_use]
    pub fn internal(message: impl Into<String>) -> Self {
        Error::sql("XX000", message)
    }

    #[must_use]
    pub fn sqlstate(&self) -> &str {
        match self {
            Error::Sql { sqlstate, .. } => sqlstate,
            Error::Catalog(CatalogError::TableExists(_)) => "42P07",
            Error::Catalog(CatalogError::TableNotFound(_)) => "42P01",
            Error::Catalog(CatalogError::IndexExists(_)) => "42P07",
            Error::Catalog(CatalogError::IndexNotFound(_)) => "42704",
            Error::Catalog(CatalogError::ViewExists(_)) => "42P07",
            Error::Catalog(CatalogError::ViewNotFound(_)) => "42P01",
            Error::Catalog(CatalogError::SequenceExists(_)) => "42P07",
            Error::Catalog(CatalogError::SequenceNotFound(_)) => "42P01",
            Error::Catalog(CatalogError::Corrupted(_)) => "XX000",
            Error::Catalog(CatalogError::Storage(error)) => storage_sqlstate(error),
            Error::Catalog(CatalogError::Encoding(_)) => "XX000",
            Error::Storage(error) => storage_sqlstate(error),
            Error::Encoding(_) => "XX000",
        }
    }

    #[must_use]
    pub fn position(&self) -> Option<usize> {
        match self {
            Error::Sql { position, .. } => *position,
            _ => None,
        }
    }
}

fn storage_sqlstate(error: &StorageError) -> &'static str {
    match error {
        StorageError::Conflict => "40001",
        StorageError::Deadlock => "40P01",
        StorageError::LockTimeout => "55P03",
        StorageError::LockConflict => "55006",
        StorageError::Io(_) => "58030",
        StorageError::Corruption(_) => "XX000",
        StorageError::Unsupported(_) => "0A000",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    pub ty: ColumnType,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryResult {
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<Vec<Value>>,
    pub affected: u64,
}

impl QueryResult {
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }
}

pub struct Session {
    engine: Arc<dyn Engine>,
    locks: Arc<LockManager>,
    ctx: exec::ExecContext,
    tx: Option<txn::BufferedTxn>,
    aborted: bool,
    cache: HashMap<String, ast::Statement>,
}

impl Session {
    #[must_use]
    pub fn new(engine: Arc<dyn Engine>) -> Self {
        Self::with_lock_manager(engine, Arc::new(LockManager::new()))
    }

    #[must_use]
    pub fn with_lock_manager(engine: Arc<dyn Engine>, locks: Arc<LockManager>) -> Self {
        Self {
            ctx: exec::ExecContext::new(Arc::clone(&engine)),
            engine,
            locks,
            tx: None,
            aborted: false,
            cache: HashMap::new(),
        }
    }

    #[must_use]
    pub fn transaction_status(&self) -> u8 {
        if self.aborted {
            b'E'
        } else if self.tx.is_some() {
            b'T'
        } else {
            b'I'
        }
    }

    /// 仅用于扩展查询的 Describe：在不修改数据的前提下推断 SELECT 的结果列。
    pub fn describe(&mut self, sql: &str, params: &[Value]) -> Result<Option<Vec<ColumnInfo>>> {
        let statement = parser::parse(sql)?;
        let ast::Statement::Select(query) = statement else {
            return Ok(None);
        };
        let read = self.engine.begin_read()?;
        let relation = exec::execute_query(&*read, &mut self.ctx, &query, params)?;
        Ok(Some(
            relation
                .columns
                .into_iter()
                .map(|column| ColumnInfo {
                    name: column.name,
                    ty: column.ty,
                })
                .collect(),
        ))
    }

    pub fn set_lock_timeout(&self, timeout: Duration) {
        self.locks.set_timeout(timeout);
    }

    pub fn execute(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        let statement = if let Some(cached) = self.cache.get(sql) {
            cached.clone()
        } else {
            let parsed = parser::parse(sql)?;
            if !is_schema_statement(&parsed) && self.cache.len() < 64 {
                self.cache.insert(sql.to_string(), parsed.clone());
            }
            parsed
        };

        if self.aborted
            && !matches!(
                statement,
                ast::Statement::Commit | ast::Statement::Rollback | ast::Statement::RollbackTo(_)
            )
        {
            return Err(Error::sql(
                "25P02",
                "current transaction is aborted, commands ignored until end of transaction block",
            ));
        }

        match statement {
            ast::Statement::Begin { isolation } => {
                if self.tx.is_some() {
                    return Err(Error::sql(
                        "25001",
                        "there is already a transaction in progress",
                    ));
                }
                let isolation = isolation.unwrap_or(ast::Isolation::ReadCommitted);
                if isolation == ast::Isolation::Serializable {
                    return Err(Error::sql("0A000", "SERIALIZABLE is not supported in M2"));
                }
                self.tx = Some(txn::BufferedTxn::new(
                    Arc::clone(&self.engine),
                    Arc::clone(&self.locks),
                    isolation,
                )?);
                Ok(QueryResult::empty())
            }
            ast::Statement::SetTransaction { isolation } => {
                if isolation == ast::Isolation::Serializable {
                    return Err(Error::sql("0A000", "SERIALIZABLE is not supported in M2"));
                }
                let Some(tx) = self.tx.as_mut() else {
                    return Err(Error::sql("25P01", "no transaction in progress"));
                };
                tx.set_isolation(isolation).map_err(|_| {
                    Error::sql(
                        "25001",
                        "cannot change isolation level after transaction start",
                    )
                })?;
                Ok(QueryResult::empty())
            }
            ast::Statement::Commit => {
                if self.aborted {
                    if let Some(tx) = self.tx.take() {
                        tx.rollback();
                    }
                    self.aborted = false;
                    return Err(Error::sql(
                        "25P02",
                        "current transaction is aborted; COMMIT rolled back",
                    ));
                }
                if let Some(tx) = self.tx.take() {
                    tx.commit()?;
                }
                self.aborted = false;
                Ok(QueryResult::empty())
            }
            ast::Statement::Rollback => {
                if let Some(tx) = self.tx.take() {
                    tx.rollback();
                }
                self.aborted = false;
                Ok(QueryResult::empty())
            }
            ast::Statement::Savepoint(name) => {
                let Some(tx) = self.tx.as_mut() else {
                    return Err(Error::sql("25P01", "no transaction in progress"));
                };
                tx.savepoint(&name);
                Ok(QueryResult::empty())
            }
            ast::Statement::RollbackTo(name) => {
                let Some(tx) = self.tx.as_mut() else {
                    return Err(Error::sql("25P01", "no transaction in progress"));
                };
                tx.rollback_to(&name).map_err(|_| {
                    Error::sql("3B001", format!("savepoint \"{name}\" does not exist"))
                })?;
                Ok(QueryResult::empty())
            }
            ast::Statement::ReleaseSavepoint(name) => {
                let Some(tx) = self.tx.as_mut() else {
                    return Err(Error::sql("25P01", "no transaction in progress"));
                };
                tx.release_savepoint(&name).map_err(|_| {
                    Error::sql("3B001", format!("savepoint \"{name}\" does not exist"))
                })?;
                Ok(QueryResult::empty())
            }
            ast::Statement::Explain { analyze, statement } => {
                if analyze {
                    let ast::Statement::Select(query) = statement.as_ref() else {
                        return Err(Error::sql("0A000", "EXPLAIN ANALYZE only supports SELECT"));
                    };
                    let start = Instant::now();
                    let result = self.select(query, params)?;
                    let elapsed = start.elapsed();
                    let mut plan = if let Some(tx) = self.tx.as_ref() {
                        exec::explain(&statement, tx.as_read(), &mut self.ctx, params)?
                    } else {
                        let read = self.engine.begin_read()?;
                        exec::explain(&statement, &*read, &mut self.ctx, params)?
                    };
                    plan.rows.push(vec![Value::Text(format!(
                        "Execution: actual rows={} time={:.3} ms",
                        result.rows.len(),
                        elapsed.as_secs_f64() * 1000.0
                    ))]);
                    Ok(plan)
                } else {
                    let result = if let Some(tx) = self.tx.as_ref() {
                        exec::explain(&statement, tx.as_read(), &mut self.ctx, params)?
                    } else {
                        let read = self.engine.begin_read()?;
                        exec::explain(&statement, &*read, &mut self.ctx, params)?
                    };
                    Ok(result)
                }
            }
            ast::Statement::Select(query) => self.select(&query, params),
            other => self.mutate(other, params),
        }
    }

    pub fn query(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        self.execute(sql, params)
    }

    fn select(&mut self, query: &ast::Query, params: &[Value]) -> Result<QueryResult> {
        if let Some(tx) = self.tx.as_mut() {
            tx.refresh_snapshot()?;
            tx.mark_started();
            let relation = exec::execute_query(tx.as_read(), &mut self.ctx, query, params)?;
            if let Some(mode) = query.lock {
                if relation.rows.len() != relation.keys.len() {
                    return Err(Error::sql(
                        "0A000",
                        "FOR UPDATE is only supported for simple single-table queries",
                    ));
                }
                let exclusive = mode == ast::LockMode::Update;
                for key in &relation.keys {
                    tx.lock(key, exclusive)?;
                }
            }
            return Ok(to_result(relation));
        }

        if let Some(mode) = query.lock {
            let mut tx = txn::BufferedTxn::new(
                Arc::clone(&self.engine),
                Arc::clone(&self.locks),
                ast::Isolation::ReadCommitted,
            )?;
            let relation = exec::execute_query(tx.as_read(), &mut self.ctx, query, params)?;
            if relation.rows.len() != relation.keys.len() {
                return Err(Error::sql(
                    "0A000",
                    "FOR UPDATE is only supported for simple single-table queries",
                ));
            }
            let exclusive = mode == ast::LockMode::Update;
            for key in &relation.keys {
                tx.lock(key, exclusive)?;
            }
            tx.commit()?;
            return Ok(to_result(relation));
        }

        let read = self.engine.begin_read()?;
        let relation = exec::execute_query(&*read, &mut self.ctx, query, params)?;
        Ok(to_result(relation))
    }

    fn mutate(&mut self, statement: ast::Statement, params: &[Value]) -> Result<QueryResult> {
        let schema_change = is_schema_statement(&statement);
        let result = if let Some(tx) = self.tx.as_mut() {
            tx.refresh_snapshot()?;
            tx.mark_started();
            let result = exec::execute_mutation(tx, &mut self.ctx, statement, params);
            if result.is_err() {
                self.aborted = true;
            }
            result
        } else {
            let mut tx = txn::BufferedTxn::new(
                Arc::clone(&self.engine),
                Arc::clone(&self.locks),
                ast::Isolation::ReadCommitted,
            )?;
            let result = exec::execute_mutation(&mut tx, &mut self.ctx, statement, params)?;
            tx.commit()?;
            Ok(result)
        };
        if schema_change && result.is_ok() {
            self.cache.clear();
        }
        result
    }
}

fn is_schema_statement(statement: &ast::Statement) -> bool {
    matches!(
        statement,
        ast::Statement::CreateTable { .. }
            | ast::Statement::DropTable { .. }
            | ast::Statement::CreateIndex { .. }
            | ast::Statement::DropIndex { .. }
            | ast::Statement::CreateView { .. }
            | ast::Statement::DropView { .. }
            | ast::Statement::CreateSequence { .. }
            | ast::Statement::DropSequence { .. }
            | ast::Statement::Analyze { .. }
    )
}

fn to_result(relation: exec::Relation) -> QueryResult {
    QueryResult {
        columns: relation
            .columns
            .into_iter()
            .map(|column| ColumnInfo {
                name: column.name,
                ty: column.ty,
            })
            .collect(),
        rows: relation.rows,
        affected: 0,
    }
}
