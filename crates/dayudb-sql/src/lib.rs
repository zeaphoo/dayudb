//! dayudb 的 SQL 前端与执行器。

pub mod activity;
pub mod ast;
pub mod audit;
pub mod auth;
mod catalog_views;
pub mod copy;
mod exec;
pub mod json;
pub mod lexer;
pub mod parser;
mod settings;
pub mod snapshot;
mod txn;
pub mod value;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dayudb_catalog::{ColumnType, Error as CatalogError};
use dayudb_storage::{Engine, Error as StorageError, WriteTransaction};

pub use ast::CopyStatement;
pub use audit::{AuditEvent, AuditMode, AuditVerification};
pub use copy::{CopyFormat, CopyOptions};

/// 协议层用：解析一条 `COPY` 语句（表名/列/方向/选项）；非 COPY 返回 `None`。
pub fn parse_copy(sql: &str) -> Result<Option<CopyStatement>> {
    match parser::parse(sql)? {
        ast::Statement::Copy(copy) => Ok(Some(copy)),
        _ => Ok(None),
    }
}

/// 声明类型名（`int4`/`varchar`…）到 PostgreSQL OID 的映射，供线协议使用。
#[must_use]
pub fn declared_oid(name: &str, canonical: ColumnType) -> u32 {
    u32::try_from(catalog_views::declared_oid(name, canonical)).unwrap_or(0)
}

/// 声明类型名的 `pg_type.typlen`。
#[must_use]
pub fn declared_size(name: &str, canonical: ColumnType) -> i16 {
    i16::try_from(catalog_views::declared_size(name, canonical)).unwrap_or(-1)
}
pub use txn::LockManager;
pub use value::{array_literal, parse_array_literal, Value};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{message}")]
    Sql {
        sqlstate: String,
        message: String,
        detail: Option<String>,
        hint: Option<String>,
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
            detail: None,
            hint: None,
            position: None,
        }
    }

    /// 附加强制性补充信息（`ErrorResponse.D`）。
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        if let Error::Sql { detail: slot, .. } = &mut self {
            *slot = Some(detail.into());
        }
        self
    }

    /// 附加错误位置（字节偏移；服务端会转成 1-based 字符位置）。
    #[must_use]
    pub fn with_position(mut self, position: usize) -> Self {
        if let Error::Sql { position: slot, .. } = &mut self {
            if slot.is_none() {
                *slot = Some(position);
            }
        }
        self
    }

    /// 附加修复建议（`ErrorResponse.H`）。
    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        if let Error::Sql { hint: slot, .. } = &mut self {
            *slot = Some(hint.into());
        }
        self
    }

    #[must_use]
    pub fn detail(&self) -> Option<&str> {
        match self {
            Error::Sql { detail, .. } => detail.as_deref(),
            _ => None,
        }
    }

    #[must_use]
    pub fn hint(&self) -> Option<&str> {
        match self {
            Error::Sql { hint, .. } => hint.as_deref(),
            _ => None,
        }
    }

    #[must_use]
    pub fn at(state: &'static str, message: impl Into<String>, position: usize) -> Self {
        Error::Sql {
            sqlstate: state.into(),
            message: message.into(),
            detail: None,
            hint: None,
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
            Error::Catalog(CatalogError::RoleExists(_)) => "42710",
            Error::Catalog(CatalogError::RoleNotFound(_)) => "42704",
            Error::Catalog(CatalogError::FunctionExists(_)) => "42723",
            Error::Catalog(CatalogError::TriggerExists(_)) => "42710",
            Error::Catalog(CatalogError::MaterializedViewExists(_)) => "42P07",
            Error::Catalog(CatalogError::TypeExists(_)) => "42710",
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

/// 列的 PostgreSQL 声明类型名与 typmod；`name = None` 表示按规范类型上报。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeclaredColumn {
    pub name: Option<String>,
    pub modifier: i32,
}

impl DeclaredColumn {
    /// 从 Catalog 列元数据构造；`declared_type` 为 `int4` / `varchar` 等。
    #[must_use]
    pub fn from_catalog(column: &dayudb_catalog::Column) -> Self {
        Self {
            name: Some(column.declared_type.clone()),
            modifier: column.type_modifier,
        }
    }

    #[must_use]
    pub fn is_declared(&self) -> bool {
        self.name.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    pub ty: ColumnType,
    /// 来自表列时携带声明类型；表达式结果为 `None`。
    pub declared: DeclaredColumn,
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

/// `Session::stream_select` 的一批结果；`last_key` 用作下一批的 keyset 起点。
#[derive(Debug, Clone, Default)]
pub struct StreamBatch {
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<Vec<Value>>,
    pub last_key: Option<Vec<u8>>,
    pub done: bool,
}

#[derive(Debug, Clone)]
struct Cursor {
    result: QueryResult,
    position: usize,
    hold: bool,
}

pub struct Session {
    engine: Arc<dyn Engine>,
    locks: Arc<LockManager>,
    ctx: exec::ExecContext,
    tx: Option<txn::BufferedTxn>,
    implicit: bool,
    aborted: bool,
    cache: HashMap<String, ast::Statement>,
    prepared: HashMap<String, ast::Statement>,
    cursors: HashMap<String, Cursor>,
    settings: HashMap<String, String>,
    /// `SET LOCAL`：仅当前事务内有效。
    local: HashMap<String, String>,
    /// 事务开始时的会话值；回滚时恢复。
    tx_settings_backup: Option<HashMap<String, String>>,
    user: String,
    pid: i64,
    audit: AuditMode,
    client: Option<String>,
    /// 已提交的 `LISTEN` 订阅。
    listened: std::collections::HashSet<String>,
    /// 事务内待生效的订阅变更（提交时应用、回滚时丢弃）。
    pending_listen: Vec<PendingSubscription>,
    /// 事务内待发送的 `NOTIFY`（按 `(channel, payload)` 去重）。
    pending_notify: Vec<(String, String)>,
    /// 已提交、等待调用方投递的通知。
    committed_notify: Vec<(String, String)>,
    /// savepoint → (pending_listen, pending_notify) 快照。
    savepoint_notify: Vec<NotifySavepoint>,
    /// 枚举顺序表是否已加载（schema 变化后置 false）。
    enum_orders_loaded: bool,
}

/// savepoint 处的通知/订阅状态快照。
type NotifySavepoint = (String, Vec<PendingSubscription>, Vec<(String, String)>);

/// 事务内待生效的订阅变更。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingSubscription {
    Listen(String),
    Unlisten(String),
    UnlistenAll,
}

impl Session {
    #[must_use]
    pub fn new(engine: Arc<dyn Engine>) -> Self {
        Self::with_lock_manager(engine, Arc::new(LockManager::new()))
    }

    #[must_use]
    pub fn with_lock_manager(engine: Arc<dyn Engine>, locks: Arc<LockManager>) -> Self {
        let pid = activity::register(dayudb_catalog::BOOTSTRAP_USER);
        let mut ctx = exec::ExecContext::new(Arc::clone(&engine));
        ctx.temp_schema = Some(format!("pg_temp_{pid}"));
        Self {
            ctx,
            engine,
            locks,
            tx: None,
            implicit: false,
            aborted: false,
            cache: HashMap::new(),
            prepared: HashMap::new(),
            cursors: HashMap::new(),
            settings: settings::defaults(),
            local: HashMap::new(),
            tx_settings_backup: None,
            user: dayudb_catalog::BOOTSTRAP_USER.to_string(),
            pid,
            audit: AuditMode::Off,
            listened: std::collections::HashSet::new(),
            pending_listen: Vec::new(),
            pending_notify: Vec::new(),
            committed_notify: Vec::new(),
            savepoint_notify: Vec::new(),
            enum_orders_loaded: false,
            client: None,
        }
    }

    /// 当前会话用户；服务端用启动包中的 `user`，嵌入式默认 `dayudb`。
    #[must_use]
    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn set_user(&mut self, user: impl Into<String>) {
        let user = user.into();
        activity::set_user(self.pid, &user);
        self.ctx.set_user(user.clone());
        self.ctx.session_user = Some(user.clone());
        self.settings
            .insert("session_authorization".to_string(), user.clone());
        self.user = user;
    }

    /// 设置审计模式；`off` 关闭。
    pub fn set_audit_mode(&mut self, mode: AuditMode) {
        self.audit = mode;
    }

    #[must_use]
    pub fn audit_mode(&self) -> AuditMode {
        self.audit
    }

    /// 服务端在握手后设置客户端地址，用于审计事件。
    pub fn set_client(&mut self, client: Option<String>) {
        self.client = client;
    }

    /// 读取会话参数（如 `application_name`）。
    #[must_use]
    pub fn setting(&self, name: &str) -> Option<&str> {
        self.effective(name)
    }

    /// `local` 覆盖会话值；键统一小写。
    fn effective(&self, name: &str) -> Option<&str> {
        let key = name.to_ascii_lowercase();
        self.local
            .get(&key)
            .or_else(|| self.settings.get(&key))
            .map(String::as_str)
    }

    /// `synchronous_commit` 是否要求提交后 fsync。
    fn synchronous_commit(&self) -> bool {
        self.effective("synchronous_commit") != Some("off")
    }

    /// 当前语句的截止时间；`statement_timeout = 0` 表示不限制。
    fn statement_deadline(&self) -> Option<Instant> {
        let timeout = settings::parse_duration(self.effective("statement_timeout")?).ok()?;
        (!timeout.is_zero()).then(|| Instant::now() + timeout)
    }

    fn begin_settings_scope(&mut self) {
        self.local.clear();
        self.tx_settings_backup = Some(self.settings.clone());
    }

    fn finish_settings_scope(&mut self) {
        self.local.clear();
        self.tx_settings_backup = None;
    }

    fn rollback_settings_scope(&mut self) {
        if let Some(backup) = self.tx_settings_backup.take() {
            self.settings = backup;
        }
        self.local.clear();
    }

    /// 提交时把 `synchronous_commit` 传给事务。
    fn commit_tx(&mut self, mut tx: txn::BufferedTxn) -> Result<()> {
        tx.set_synchronous_commit(self.synchronous_commit());
        tx.commit()?;
        // 提交成功后才让 LISTEN/UNLISTEN/NOTIFY 生效（PG 语义）。
        self.commit_pending_notifications();
        Ok(())
    }

    /// 把事务内积累的订阅与通知转成「已提交」状态。
    fn commit_pending_notifications(&mut self) {
        self.apply_subscriptions();
        for (channel, payload) in std::mem::take(&mut self.pending_notify) {
            if !self
                .committed_notify
                .contains(&(channel.clone(), payload.clone()))
            {
                self.committed_notify.push((channel, payload));
            }
        }
        self.savepoint_notify.clear();
    }

    /// 把事务内的订阅变更应用到已提交集合。
    fn apply_subscriptions(&mut self) {
        for change in std::mem::take(&mut self.pending_listen) {
            match change {
                PendingSubscription::Listen(channel) => {
                    self.listened.insert(channel);
                }
                PendingSubscription::Unlisten(channel) => {
                    self.listened.remove(&channel);
                }
                PendingSubscription::UnlistenAll => self.listened.clear(),
            }
        }
    }

    /// 丢弃事务内的通知/订阅变更（回滚）。
    fn discard_pending_notifications(&mut self) {
        self.pending_listen.clear();
        self.pending_notify.clear();
        self.savepoint_notify.clear();
    }

    /// 关闭会话：删除会话私有的临时 schema（表、索引、行与目录）。
    pub fn close(&mut self) {
        let Some(schema) = self.ctx.temp_schema.clone() else {
            return;
        };
        let Ok(read) = self.engine.begin_read() else {
            return;
        };
        let exists = dayudb_catalog::get_schema(&*read, &schema)
            .map(|schema| schema.is_some())
            .unwrap_or(false);
        drop(read);
        if !exists {
            return;
        }
        let Ok(mut tx) = self.engine.begin_write() else {
            return;
        };
        exec::set_temp_schema(Some(schema.clone()));
        let _ = exec::drop_schema(&mut *tx, &self.ctx, &schema, true, true);
        let _ = tx.commit();
    }

    /// 取走已提交、待投递的通知（协议层/嵌入式调用方负责真正发送）。
    pub fn take_notifications(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.committed_notify)
    }

    /// 当前已提交的订阅频道。
    #[must_use]
    pub fn listened_channels(&self) -> Vec<String> {
        self.listened.iter().cloned().collect()
    }

    /// 会话在后端进程内的编号，对应 `pg_stat_activity.pid`。
    #[must_use]
    pub fn pid(&self) -> i64 {
        self.pid
    }

    #[must_use]
    pub fn transaction_status(&self) -> u8 {
        if self.aborted {
            b'E'
        } else if self.tx.is_some() && !self.implicit {
            b'T'
        } else {
            b'I'
        }
    }

    /// 是否存在活跃事务（显式或隐式）。
    #[must_use]
    pub fn in_transaction(&self) -> bool {
        self.tx.is_some()
    }

    /// 服务端在 Simple Query 整串或 Extended Query 周期开始时建立隐式事务。
    /// 已有事务（显式或隐式）时不重复开启；对外状态仍为 `I`。
    pub fn begin_implicit(&mut self) -> Result<()> {
        if self.tx.is_some() {
            return Ok(());
        }
        self.tx = Some(txn::BufferedTxn::new(
            Arc::clone(&self.engine),
            Arc::clone(&self.locks),
            ast::Isolation::ReadCommitted,
        )?);
        self.implicit = true;
        self.begin_settings_scope();
        Ok(())
    }

    /// 提交当前隐式事务；显式事务不受影响。提交冲突等错误会返回给调用方。
    pub fn commit_implicit(&mut self) -> Result<()> {
        if !self.implicit {
            return Ok(());
        }
        self.implicit = false;
        if let Some(tx) = self.tx.take() {
            let result = self.commit_tx(tx);
            self.finish_settings_scope();
            result?;
        }
        self.aborted = false;
        Ok(())
    }

    /// 回滚当前隐式事务；显式事务不受影响。
    pub fn rollback_implicit(&mut self) {
        if !self.implicit {
            return;
        }
        self.implicit = false;
        if let Some(tx) = self.tx.take() {
            tx.rollback();
        }
        self.rollback_settings_scope();
        self.aborted = false;
    }

    /// 按上下文推断 `$n` 参数类型；无法确定时回落为 `TEXT`。
    pub fn infer_parameter_types(
        &mut self,
        sql: &str,
        param_count: usize,
    ) -> Result<Vec<ColumnType>> {
        let statement = parser::parse(sql)?;
        if let Some(tx) = self.tx.as_ref() {
            exec::infer_parameter_types(tx.as_read(), &mut self.ctx, &statement, param_count)
        } else {
            let read = self.engine.begin_read()?;
            exec::infer_parameter_types(&*read, &mut self.ctx, &statement, param_count)
        }
    }

    /// 扩展查询的 Describe：只从 Catalog 推断结果列，不执行语句、不产生副作用。
    pub fn describe(&mut self, sql: &str, params: &[Value]) -> Result<Option<Vec<ColumnInfo>>> {
        let statement = parser::parse(sql)?;
        let columns = if let Some(tx) = self.tx.as_ref() {
            exec::describe_statement(tx.as_read(), &mut self.ctx, &statement, params)?
        } else {
            let read = self.engine.begin_read()?;
            exec::describe_statement(&*read, &mut self.ctx, &statement, params)?
        };
        Ok(columns.map(|columns| {
            columns
                .into_iter()
                .map(|column| ColumnInfo {
                    name: column.name,
                    ty: column.ty,
                    declared: column.declared,
                })
                .collect()
        }))
    }

    /// 最近一条语句从存储读取的行数（诊断用，供测试与后续 `EXPLAIN ANALYZE` 使用）。
    #[must_use]
    pub fn scan_rows(&self) -> u64 {
        self.ctx.scanned_rows
    }

    /// 简单查询的流式读取；返回 `None` 表示该语句不支持流式，调用方应回退到物化执行。
    /// `after` 是上一批最后一行的存储键（keyset 分页）。
    pub fn stream_select(
        &mut self,
        sql: &str,
        params: &[Value],
        after: Option<&[u8]>,
        max_rows: usize,
    ) -> Result<Option<StreamBatch>> {
        self.enforce_max_txn_age()?;
        let statement = parser::parse(sql)?;
        let ast::Statement::Select(query) = statement else {
            return Ok(None);
        };
        if query.limit.is_some() || query.offset.is_some() {
            return Ok(None);
        }
        let streamed = if let Some(tx) = self.tx.as_ref() {
            exec::stream_select(tx.as_read(), &mut self.ctx, &query, params, after, max_rows)?
        } else {
            let read = self.engine.begin_read()?;
            exec::stream_select(&*read, &mut self.ctx, &query, params, after, max_rows)?
        };
        Ok(streamed.map(|streamed| StreamBatch {
            columns: streamed
                .columns
                .into_iter()
                .map(|column| ColumnInfo {
                    name: column.name,
                    ty: column.ty,
                    declared: column.declared,
                })
                .collect(),
            rows: streamed.rows,
            last_key: streamed.last_key,
            done: streamed.done,
        }))
    }

    pub fn set_lock_timeout(&self, timeout: Duration) {
        self.locks.set_timeout(timeout);
    }

    pub fn execute(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        activity::set_query(self.pid, activity::STATE_ACTIVE, sql);
        if self.audit == AuditMode::Off {
            let result = self.execute_inner(sql, params);
            activity::set_query(self.pid, activity::STATE_IDLE, "");
            return result;
        }
        let started = Instant::now();
        let result = self.execute_inner(sql, params);
        activity::set_query(self.pid, activity::STATE_IDLE, "");
        self.record_audit(sql, &result, started.elapsed());
        result
    }

    /// 失败事件在事务之外写入，回滚不会丢失。
    fn record_audit(&self, sql: &str, result: &Result<QueryResult>, duration: Duration) {
        let action = audit::classify(sql);
        if !audit::should_audit(self.audit, action, result.is_err()) {
            return;
        }
        let event = AuditEvent {
            ts_micros: audit::now_micros(),
            user: self.user.clone(),
            pid: self.pid,
            database: "main".into(),
            client: self.client.clone(),
            application: self
                .settings
                .get("application_name")
                .filter(|value| !value.is_empty())
                .cloned(),
            action: action.as_str().to_string(),
            statement: audit::truncate_statement(sql),
            sqlstate: result
                .as_ref()
                .err()
                .map(|error| error.sqlstate().to_string()),
            affected: result
                .as_ref()
                .map(|result| {
                    if result.affected > 0 {
                        result.affected
                    } else {
                        result.rows.len() as u64
                    }
                })
                .unwrap_or(0),
            duration_us: duration.as_micros() as u64,
            csn: 0,
            prev_hash: Vec::new(),
            hash: Vec::new(),
        };
        if let Err(error) = audit::append(&*self.engine, event) {
            eprintln!("AUDIT ERROR: failed to append audit event: {error}");
        }
    }

    /// `RESET name` / `SET name = DEFAULT`。
    fn reset_setting(&mut self, name: &str) -> Result<()> {
        let key = name.trim().trim_matches('"').to_ascii_lowercase();
        let Some(value) = settings::default_value(&key) else {
            let state = if settings::is_known(&key) {
                "0A000"
            } else {
                "42704"
            };
            return Err(Error::sql(
                state,
                format!("unrecognized configuration parameter \"{key}\""),
            ));
        };
        self.local.remove(&key);
        self.settings.insert(key, value);
        Ok(())
    }

    /// `max_txn_age`：超限事务在下一条语句前强制回滚，释放 LSM 快照。
    fn enforce_max_txn_age(&mut self) -> Result<()> {
        let expired = self
            .tx
            .as_ref()
            .is_some_and(|tx| self.locks.expired(tx.tx_id()));
        if !expired {
            return Ok(());
        }
        if let Some(tx) = self.tx.take() {
            tx.rollback();
        }
        self.rollback_settings_scope();
        self.implicit = false;
        self.aborted = false;
        Err(Error::sql(
            "25P03",
            "transaction exceeded max_txn_age and was rolled back",
        ))
    }

    fn execute_inner(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        self.enforce_max_txn_age()?;
        let _deadline = exec::DeadlineGuard::new(self.statement_deadline());
        self.ctx.scanned_rows = 0;
        let statement = if let Some(cached) = self.cache.get(sql) {
            cached.clone()
        } else {
            let parsed = parser::parse(sql)?;
            if !is_schema_statement(&parsed) && self.cache.len() < 64 {
                self.cache.insert(sql.to_string(), parsed.clone());
            }
            parsed
        };

        self.execute_statement(statement, params)
    }

    fn execute_statement(
        &mut self,
        statement: ast::Statement,
        params: &[Value],
    ) -> Result<QueryResult> {
        // 显式事务内任何语句失败都进入 aborted（PG 语义）；事务控制语句自身除外。
        let aborts_on_error = !matches!(
            &statement,
            ast::Statement::Begin { .. }
                | ast::Statement::Commit
                | ast::Statement::Rollback
                | ast::Statement::RollbackTo(_)
                | ast::Statement::ReleaseSavepoint(_)
                | ast::Statement::SetTransaction { .. }
        );
        let result = self.execute_statement_inner(statement, params);
        if result.is_err() && aborts_on_error && self.tx.is_some() && !self.implicit {
            self.aborted = true;
        }
        result
    }

    fn execute_statement_inner(
        &mut self,
        statement: ast::Statement,
        params: &[Value],
    ) -> Result<QueryResult> {
        if !self.enum_orders_loaded {
            let read = self.engine.begin_read()?;
            exec::load_enum_orders(&*read)?;
            self.enum_orders_loaded = true;
        }
        let mut settings = self.settings.clone();
        settings.extend(self.local.clone());
        let search_path = settings
            .get("search_path")
            .cloned()
            .unwrap_or_else(|| "main".to_string());
        let mut path: Vec<String> = search_path
            .split(',')
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect();
        // 临时 schema 永远排在最前（PG 语义）；不存在时解析会跳过。
        if let Some(schema) = self.ctx.temp_schema.clone() {
            path.retain(|item| item != &schema);
            path.insert(0, schema);
        }
        exec::set_temp_schema(self.ctx.temp_schema.clone());
        exec::set_search_path(path, self.ctx.user());
        crate::value::set_date_style(settings.get("datestyle").map_or("ISO, MDY", String::as_str));
        self.ctx.set_settings(settings);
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
                let isolation = isolation.unwrap_or(ast::Isolation::ReadCommitted);
                if isolation == ast::Isolation::Serializable {
                    return Err(Error::sql("0A000", "SERIALIZABLE is not supported in M2"));
                }
                if self.implicit {
                    // 隐式事务块中的 BEGIN 把当前事务升级为显式，不重复开启。
                    if isolation != ast::Isolation::ReadCommitted {
                        if let Some(tx) = self.tx.as_mut() {
                            tx.set_isolation(isolation).map_err(|_| {
                                Error::sql(
                                    "25001",
                                    "cannot change isolation level after transaction start",
                                )
                            })?;
                        }
                    }
                    self.implicit = false;
                    return Ok(QueryResult::empty());
                }
                if self.tx.is_some() {
                    return Err(Error::sql(
                        "25001",
                        "there is already a transaction in progress",
                    ));
                }
                self.tx = Some(txn::BufferedTxn::new(
                    Arc::clone(&self.engine),
                    Arc::clone(&self.locks),
                    isolation,
                )?);
                self.begin_settings_scope();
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
                    self.rollback_settings_scope();
                    self.discard_pending_notifications();
                    self.aborted = false;
                    self.implicit = false;
                    return Err(Error::sql(
                        "25P02",
                        "current transaction is aborted; COMMIT rolled back",
                    ));
                }
                if let Some(tx) = self.tx.take() {
                    let result = self.commit_tx(tx);
                    self.finish_settings_scope();
                    result?;
                }
                self.implicit = false;
                self.aborted = false;
                self.cursors.retain(|_, cursor| cursor.hold);
                Ok(QueryResult::empty())
            }
            ast::Statement::Rollback => {
                if let Some(tx) = self.tx.take() {
                    tx.rollback();
                }
                self.rollback_settings_scope();
                self.discard_pending_notifications();
                self.implicit = false;
                self.aborted = false;
                self.cursors.clear();
                Ok(QueryResult::empty())
            }
            ast::Statement::Savepoint(name) => {
                let Some(tx) = self.tx.as_mut() else {
                    return Err(Error::sql("25P01", "no transaction in progress"));
                };
                tx.savepoint(&name);
                // 通知/订阅同样按 savepoint 回滚（PG：子事务回滚丢弃其 NOTIFY）。
                let snapshot = (
                    name.clone(),
                    self.pending_listen.clone(),
                    self.pending_notify.clone(),
                );
                if let Some(existing) = self
                    .savepoint_notify
                    .iter_mut()
                    .find(|(item, _, _)| *item == name)
                {
                    *existing = snapshot;
                } else {
                    self.savepoint_notify.push(snapshot);
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::RollbackTo(name) => {
                let Some(tx) = self.tx.as_mut() else {
                    return Err(Error::sql("25P01", "no transaction in progress"));
                };
                tx.rollback_to(&name).map_err(|_| {
                    Error::sql("3B001", format!("savepoint \"{name}\" does not exist"))
                })?;
                if let Some(position) = self
                    .savepoint_notify
                    .iter()
                    .rposition(|(item, _, _)| *item == name)
                {
                    let (_, listens, notifications) = self.savepoint_notify[position].clone();
                    self.pending_listen = listens;
                    self.pending_notify = notifications;
                    self.savepoint_notify.truncate(position + 1);
                }
                // 与 PG 一致：ROLLBACK TO SAVEPOINT 清除失败状态，事务可继续使用。
                self.aborted = false;
                Ok(QueryResult::empty())
            }
            ast::Statement::ReleaseSavepoint(name) => {
                let Some(tx) = self.tx.as_mut() else {
                    return Err(Error::sql("25P01", "no transaction in progress"));
                };
                tx.release_savepoint(&name).map_err(|_| {
                    Error::sql("3B001", format!("savepoint \"{name}\" does not exist"))
                })?;
                if let Some(position) = self
                    .savepoint_notify
                    .iter()
                    .rposition(|(item, _, _)| *item == name)
                {
                    self.savepoint_notify.remove(position);
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::Explain {
                analyze,
                costs,
                verbose,
                statement,
            } => {
                if analyze {
                    let ast::Statement::Select(query) = statement.as_ref() else {
                        return Err(Error::sql("0A000", "EXPLAIN ANALYZE only supports SELECT"));
                    };
                    let start = Instant::now();
                    let result = self.select(query, params)?;
                    let elapsed = start.elapsed();
                    let mut plan = if let Some(tx) = self.tx.as_ref() {
                        exec::explain(
                            &statement,
                            tx.as_read(),
                            &mut self.ctx,
                            params,
                            costs,
                            verbose,
                        )?
                    } else {
                        let read = self.engine.begin_read()?;
                        exec::explain(&statement, &*read, &mut self.ctx, params, costs, verbose)?
                    };
                    plan.rows.push(vec![Value::Text(format!(
                        "Execution: actual rows={} time={:.3} ms",
                        result.rows.len(),
                        elapsed.as_secs_f64() * 1000.0
                    ))]);
                    Ok(plan)
                } else {
                    let result = if let Some(tx) = self.tx.as_ref() {
                        exec::explain(
                            &statement,
                            tx.as_read(),
                            &mut self.ctx,
                            params,
                            costs,
                            verbose,
                        )?
                    } else {
                        let read = self.engine.begin_read()?;
                        exec::explain(&statement, &*read, &mut self.ctx, params, costs, verbose)?
                    };
                    Ok(result)
                }
            }
            ast::Statement::Prepare { name, statement } => {
                if self.prepared.contains_key(&name) {
                    return Err(Error::sql(
                        "42P05",
                        format!("prepared statement \"{name}\" already exists"),
                    ));
                }
                self.prepared.insert(name, *statement);
                Ok(QueryResult::empty())
            }
            ast::Statement::ExecutePrepared { name, params } => {
                let Some(statement) = self.prepared.get(&name).cloned() else {
                    return Err(Error::sql(
                        "26000",
                        format!("prepared statement \"{name}\" does not exist"),
                    ));
                };
                let values = params
                    .iter()
                    .map(|expr| exec::eval_constant(Arc::clone(&self.engine), expr, &[]))
                    .collect::<Result<Vec<_>>>()?;
                self.execute_statement(statement, &values)
            }
            ast::Statement::Deallocate { name } => {
                if let Some(name) = name {
                    if self.prepared.remove(&name).is_none() {
                        return Err(Error::sql(
                            "26000",
                            format!("prepared statement \"{name}\" does not exist"),
                        ));
                    }
                } else {
                    self.prepared.clear();
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::DeclareCursor { name, query, hold } => {
                if self.tx.is_none() {
                    return Err(Error::sql(
                        "25P01",
                        "DECLARE CURSOR can only be used in transaction blocks",
                    ));
                }
                if self.cursors.contains_key(&name) {
                    return Err(Error::sql(
                        "42P03",
                        format!("cursor \"{name}\" already exists"),
                    ));
                }
                let result = self.select(&query, params)?;
                self.cursors.insert(
                    name,
                    Cursor {
                        position: 0,
                        result,
                        hold,
                    },
                );
                Ok(QueryResult::empty())
            }
            ast::Statement::Fetch {
                name,
                direction,
                count,
                all,
            } => self.fetch_cursor(&name, direction, count, all, false),
            ast::Statement::Move {
                name,
                direction,
                count,
                all,
            } => self.fetch_cursor(&name, direction, count, all, true),
            ast::Statement::CloseCursor { name } => {
                if let Some(name) = name {
                    if self.cursors.remove(&name).is_none() {
                        return Err(Error::sql(
                            "34000",
                            format!("cursor \"{name}\" does not exist"),
                        ));
                    }
                } else {
                    self.cursors.clear();
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::SetRole { role } => {
                let target = role.unwrap_or_else(|| {
                    self.ctx
                        .session_user
                        .clone()
                        .unwrap_or_else(|| self.user.clone())
                });
                if target != dayudb_catalog::BOOTSTRAP_USER {
                    let read = self.engine.begin_read()?;
                    if dayudb_catalog::get_role(&*read, &target)?.is_none() {
                        return Err(Error::sql(
                            "42704",
                            format!("role \"{target}\" does not exist"),
                        ));
                    }
                }
                // `session_user` 保持不变；权限检查用 `current_user`。
                if self.ctx.session_user.is_none() {
                    self.ctx.session_user = Some(self.user.clone());
                }
                self.ctx.set_user(target);
                Ok(QueryResult::empty())
            }
            ast::Statement::SetSessionAuthorization { role } => {
                let target = role.unwrap_or_else(|| dayudb_catalog::BOOTSTRAP_USER.to_string());
                if target != dayudb_catalog::BOOTSTRAP_USER {
                    let read = self.engine.begin_read()?;
                    if dayudb_catalog::get_role(&*read, &target)?.is_none() {
                        return Err(Error::sql(
                            "42704",
                            format!("role \"{target}\" does not exist"),
                        ));
                    }
                }
                self.set_user(target);
                Ok(QueryResult::empty())
            }
            ast::Statement::SetVariable { name, value, local } => {
                if value.trim().eq_ignore_ascii_case("default") {
                    self.reset_setting(&name)?;
                    return Ok(QueryResult::empty());
                }
                let (name, value) = settings::set(&name, &value)?;
                if local {
                    if self.tx.is_none() {
                        return Err(Error::sql(
                            "25P01",
                            "SET LOCAL can only be used in transaction blocks",
                        ));
                    }
                    self.local.insert(name, value);
                } else {
                    self.settings.insert(name, value);
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::Show { name } => {
                if name.eq_ignore_ascii_case("all") {
                    let columns = vec![
                        ColumnInfo {
                            name: "name".into(),
                            ty: dayudb_catalog::ColumnType::Text,
                            declared: DeclaredColumn::default(),
                        },
                        ColumnInfo {
                            name: "setting".into(),
                            ty: dayudb_catalog::ColumnType::Text,
                            declared: DeclaredColumn::default(),
                        },
                    ];
                    let mut merged: BTreeMap<String, String> = self
                        .settings
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    for (key, value) in &self.local {
                        merged.insert(key.clone(), value.clone());
                    }
                    let mut rows: Vec<Vec<Value>> = merged
                        .into_iter()
                        .map(|(name, value)| vec![Value::Text(name), Value::Text(value)])
                        .collect();
                    rows.sort_by(|a, b| a[0].format().cmp(&b[0].format()));
                    return Ok(QueryResult {
                        columns,
                        rows,
                        affected: 0,
                    });
                }
                let key = name.trim().trim_matches('"').to_ascii_lowercase();
                let Some(value) = self.effective(&key) else {
                    return Err(Error::sql(
                        "42704",
                        format!("unrecognized configuration parameter \"{key}\""),
                    ));
                };
                let value = value.to_string();
                Ok(QueryResult {
                    columns: vec![ColumnInfo {
                        name,
                        ty: dayudb_catalog::ColumnType::Text,
                        declared: DeclaredColumn::default(),
                    }],
                    rows: vec![vec![Value::Text(value)]],
                    affected: 0,
                })
            }
            ast::Statement::Vacuum { analyze, table } => {
                // Fjall 没有回收语义：普通 VACUUM 是空操作；`VACUUM ANALYZE` 真跑统计。
                if !analyze {
                    return Ok(QueryResult::empty());
                }
                let Some(tx) = self.tx.as_mut() else {
                    // 自动提交：借一个写事务跑 ANALYZE。
                    let mut tx = txn::BufferedTxn::new(
                        Arc::clone(&self.engine),
                        Arc::clone(&self.locks),
                        ast::Isolation::ReadCommitted,
                    )?;
                    let result = exec::analyze_statement(&mut tx, table.as_deref())?;
                    self.commit_tx(tx)?;
                    return Ok(result);
                };
                exec::analyze_statement(tx, table.as_deref())
            }
            ast::Statement::LockTable {
                tables,
                mode,
                nowait,
            } => {
                let Some(tx) = self.tx.as_mut() else {
                    return Err(Error::sql(
                        "25P01",
                        "LOCK TABLE can only be used in transaction blocks",
                    ));
                };
                for table in &tables {
                    exec::lock_table(tx, table, mode, nowait)?;
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::Listen { channel } => {
                self.pending_listen
                    .push(PendingSubscription::Listen(channel));
                // 没有显式事务（嵌入式/自动提交）时立即生效；协议层在批次结束提交。
                if self.tx.is_none() {
                    self.commit_pending_notifications();
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::Unlisten { channel } => {
                self.pending_listen.push(match channel {
                    Some(channel) => PendingSubscription::Unlisten(channel),
                    None => PendingSubscription::UnlistenAll,
                });
                if self.tx.is_none() {
                    self.commit_pending_notifications();
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::Notify { channel, payload } => {
                // 同一事务内相同 (channel, payload) 只发一次（PG 语义）。
                if !self
                    .pending_notify
                    .iter()
                    .any(|(existing, text)| *existing == channel && *text == payload)
                {
                    self.pending_notify.push((channel, payload));
                }
                if self.tx.is_none() {
                    self.commit_pending_notifications();
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::ResetVariable { name } => {
                if let Some(name) = name {
                    self.reset_setting(&name)?;
                } else {
                    self.settings = settings::defaults();
                    self.local.clear();
                }
                Ok(QueryResult::empty())
            }
            ast::Statement::BackupSnapshot { path } => {
                let read = self.engine.begin_read()?;
                if !self.ctx.is_superuser(&*read)? {
                    return Err(Error::sql(
                        "42501",
                        "permission denied to back up the database",
                    ));
                }
                let info = snapshot::backup(&*self.engine, std::path::Path::new(&path))?;
                Ok(QueryResult {
                    affected: info.entries,
                    ..QueryResult::empty()
                })
            }
            ast::Statement::Select(query) => self.select(&query, params),
            other => self.mutate(other, params),
        }
    }

    fn fetch_cursor(
        &mut self,
        name: &str,
        direction: ast::FetchDirection,
        count: Option<u64>,
        all: bool,
        move_only: bool,
    ) -> Result<QueryResult> {
        let Some(cursor) = self.cursors.get_mut(name) else {
            return Err(Error::sql(
                "34000",
                format!("cursor \"{name}\" does not exist"),
            ));
        };
        let total = cursor.result.rows.len();
        let amount = if all {
            total
        } else {
            count.unwrap_or(1) as usize
        };
        let (start, end) = match direction {
            ast::FetchDirection::Forward => {
                let start = cursor.position.min(total);
                let end = start.saturating_add(amount).min(total);
                cursor.position = end;
                (start, end)
            }
            ast::FetchDirection::Backward => {
                let end = cursor.position.min(total);
                let start = end.saturating_sub(amount);
                cursor.position = start;
                (start, end)
            }
        };
        let mut rows = cursor.result.rows[start..end].to_vec();
        if direction == ast::FetchDirection::Backward {
            rows.reverse();
        }
        if move_only {
            return Ok(QueryResult {
                affected: rows.len() as u64,
                ..QueryResult::empty()
            });
        }
        Ok(QueryResult {
            columns: cursor.result.columns.clone(),
            rows,
            affected: 0,
        })
    }

    pub fn query(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        self.execute(sql, params)
    }

    fn select(&mut self, query: &ast::Query, params: &[Value]) -> Result<QueryResult> {
        // SKIP LOCKED 必须在 LIMIT 之前跳过已锁行：先取全量再截断。
        let mut effective = query.clone();
        if query.lock.is_some() && query.lock_wait == ast::LockWait::SkipLocked {
            effective.limit = None;
        }
        if let Some(tx) = self.tx.as_mut() {
            tx.refresh_snapshot()?;
            tx.mark_started();
            let mut relation =
                exec::execute_query(tx.as_read(), &mut self.ctx, &effective, params)?;
            if let Some(mode) = query.lock {
                if relation.rows.len() != relation.keys.len() {
                    return Err(Error::sql(
                        "0A000",
                        "FOR UPDATE is only supported for simple single-table queries",
                    ));
                }
                let exclusive = mode == ast::LockMode::Update;
                lock_rows(tx, &mut relation, exclusive, query.lock_wait)?;
            }
            truncate_limit(&mut relation, query.limit);
            return Ok(to_result(relation));
        }

        if let Some(mode) = query.lock {
            let mut tx = txn::BufferedTxn::new(
                Arc::clone(&self.engine),
                Arc::clone(&self.locks),
                ast::Isolation::ReadCommitted,
            )?;
            let mut relation =
                exec::execute_query(tx.as_read(), &mut self.ctx, &effective, params)?;
            if relation.rows.len() != relation.keys.len() {
                return Err(Error::sql(
                    "0A000",
                    "FOR UPDATE is only supported for simple single-table queries",
                ));
            }
            let exclusive = mode == ast::LockMode::Update;
            lock_rows(&mut tx, &mut relation, exclusive, query.lock_wait)?;
            truncate_limit(&mut relation, query.limit);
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
            if result.is_err() && !self.implicit {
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
            self.commit_tx(tx)?;
            Ok(result)
        };
        if schema_change && result.is_ok() {
            self.cache.clear();
            self.enum_orders_loaded = false;
        }
        result
    }
}

fn is_schema_statement(statement: &ast::Statement) -> bool {
    matches!(
        statement,
        ast::Statement::CreateTableAs { .. }
            | ast::Statement::CreateTable { .. }
            | ast::Statement::DropTable { .. }
            | ast::Statement::Truncate { .. }
            | ast::Statement::AlterTable { .. }
            | ast::Statement::CreateIndex { .. }
            | ast::Statement::DropIndex { .. }
            | ast::Statement::CreateView { .. }
            | ast::Statement::DropView { .. }
            | ast::Statement::CreateSequence { .. }
            | ast::Statement::DropSequence { .. }
            | ast::Statement::Analyze { .. }
            | ast::Statement::CreateEnum { .. }
            | ast::Statement::AlterTypeAddValue { .. }
            | ast::Statement::AlterTypeRenameValue { .. }
            | ast::Statement::DropType { .. }
            | ast::Statement::CreateDomain { .. }
            | ast::Statement::DropDomain { .. }
    )
}

fn lock_rows(
    tx: &mut txn::BufferedTxn,
    relation: &mut exec::Relation,
    exclusive: bool,
    wait: ast::LockWait,
) -> Result<()> {
    match wait {
        ast::LockWait::Block => {
            for key in &relation.keys {
                tx.lock(key, exclusive)?;
            }
        }
        ast::LockWait::NoWait => {
            for key in &relation.keys {
                if !tx.try_lock(key, exclusive)? {
                    return Err(Error::sql("55P03", "could not obtain lock on row"));
                }
            }
        }
        ast::LockWait::SkipLocked => {
            let mut keep = Vec::new();
            for (index, key) in relation.keys.iter().enumerate() {
                if tx.try_lock(key, exclusive)? {
                    keep.push(index);
                }
            }
            if keep.len() != relation.keys.len() {
                relation.keys = keep
                    .iter()
                    .map(|index| relation.keys[*index].clone())
                    .collect();
                relation.rows = keep
                    .iter()
                    .map(|index| relation.rows[*index].clone())
                    .collect();
            }
        }
    }
    Ok(())
}

fn truncate_limit(relation: &mut exec::Relation, limit: Option<u64>) {
    if let Some(limit) = limit {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        relation.rows.truncate(limit);
        relation.keys.truncate(limit);
    }
}

fn to_result(relation: exec::Relation) -> QueryResult {
    QueryResult {
        columns: relation
            .columns
            .into_iter()
            .map(|column| ColumnInfo {
                name: column.name,
                ty: column.ty,
                declared: column.declared,
            })
            .collect(),
        rows: relation.rows,
        affected: 0,
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // 兜底：会话对象销毁时删除临时 schema（正常路径由 `close()` 完成）。
        self.close();
        activity::unregister(self.pid);
    }
}
