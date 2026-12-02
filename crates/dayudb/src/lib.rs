//! dayudb 嵌入式 API 门面：装配 Fjall 存储、SQL 会话与事务。
//!
//! 服务端形态将复用同一 `Session`，因此这里是两种部署方式的共同入口。

mod backup;

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use dayudb_storage::Durability;
use dayudb_storage::{Engine, EngineOptions};
use dayudb_storage_fjall::FjallEngine;

pub use backup::{
    apply_changes, changes, current_csn, dump, export_changes, physical_backup, physical_restore,
    prune_changes, replay_changes, restore, verify_backup, BackupError, ChangesInfo, SnapshotInfo,
};

/// `e:<enum>` / `d:<domain>` → 用于 SQL 的类型名。
#[must_use]
pub fn quote_type_name(reference: &str) -> String {
    reference
        .split_once(':')
        .map_or(reference, |(_, name)| name)
        .to_string()
}
pub use dayudb_catalog::{ArrayKind, ChangeEntry, ColumnType, Role, ScramVerifier};
pub use dayudb_sql::audit::{format_time as format_audit_time, parse_time as parse_audit_time};
pub use dayudb_sql::auth::{parse_verifier, scram_verifier, scram_verifier_with};
pub use dayudb_sql::copy;
pub use dayudb_sql::json::Json;
pub use dayudb_sql::value::{
    array_literal, parse_array_literal, parse_bytea, parse_date, parse_interval, parse_numeric,
    parse_time, parse_timestamp, parse_uuid,
};
pub use dayudb_sql::{
    declared_oid, declared_size, parse_copy, AuditEvent, AuditMode, AuditVerification, ColumnInfo,
    CopyFormat, CopyOptions, CopyStatement, DeclaredColumn, Error, LockManager, QueryResult,
    Session, StreamBatch, Value,
};

/// 打开数据库时的错误。
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error(transparent)]
    Storage(#[from] dayudb_storage::Error),
}

pub type Result<T> = std::result::Result<T, OpenError>;

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub durability: Durability,
    /// 长事务上限（默认 300 秒）；超过后下一条语句返回 `25P03` 并回滚，释放存储快照。
    /// `None` 或零值表示不限制。
    pub max_txn_age: Option<std::time::Duration>,
    /// 审计模式；默认关闭。
    pub audit: AuditMode,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            durability: Durability::Sync,
            max_txn_age: Some(std::time::Duration::from_secs(300)),
            audit: AuditMode::Off,
        }
    }
}

/// 一个已打开的数据库。克隆句柄共享同一个引擎。
#[derive(Clone)]
pub struct Database {
    engine: Arc<dyn Engine>,
    locks: Arc<LockManager>,
    path: PathBuf,
    audit: AuditMode,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(path, Options::default())
    }

    pub fn open_with(path: impl AsRef<Path>, options: Options) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let engine = FjallEngine::open(
            &path,
            EngineOptions {
                durability: options.durability,
            },
        )?;
        let locks = Arc::new(LockManager::new());
        locks.set_max_txn_age(options.max_txn_age);
        Ok(Self {
            engine: Arc::new(engine),
            locks,
            path,
            audit: options.audit,
        })
    }

    #[must_use]
    pub fn connect(&self) -> Session {
        let mut session =
            Session::with_lock_manager(Arc::clone(&self.engine), Arc::clone(&self.locks));
        session.set_audit_mode(self.audit);
        session
    }

    /// 以指定角色连接；权限判定基于该角色。
    #[must_use]
    /// 按名字查角色（服务端启动握手做多用户认证时使用）。
    pub fn lookup_role(&self, name: &str) -> Option<Role> {
        let read = self.engine.begin_read().ok()?;
        dayudb_catalog::get_role(&*read, name).ok().flatten()
    }

    pub fn connect_as(&self, user: impl Into<String>) -> Session {
        let mut session =
            Session::with_lock_manager(Arc::clone(&self.engine), Arc::clone(&self.locks));
        session.set_audit_mode(self.audit);
        session.set_user(user);
        session
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn flush(&self) -> Result<()> {
        self.engine.flush()?;
        Ok(())
    }

    /// 设置长事务上限；`None` 表示不限制。
    pub fn set_max_txn_age(&self, age: Option<std::time::Duration>) {
        self.locks.set_max_txn_age(age);
    }

    /// 当前活跃事务数与最老事务的持续时间。
    #[must_use]
    pub fn active_transactions(&self) -> (usize, Option<std::time::Duration>) {
        self.locks.active_transactions()
    }

    /// 按时间升序读取审计事件；`since_micros` 为下界。
    pub fn audit_events(
        &self,
        since_micros: Option<i64>,
        limit: usize,
    ) -> AuditResult<Vec<AuditEvent>> {
        Ok(dayudb_sql::audit::list(&*self.engine, since_micros, limit)?)
    }

    /// 删除早于 `before_micros` 的审计事件。
    pub fn prune_audit(&self, before_micros: i64) -> AuditResult<u64> {
        Ok(dayudb_sql::audit::prune(&*self.engine, before_micros)?)
    }

    /// 校验审计哈希链。
    pub fn verify_audit(&self) -> AuditResult<AuditVerification> {
        Ok(dayudb_sql::audit::verify(&*self.engine)?)
    }

    #[must_use]
    pub fn audit_mode(&self) -> AuditMode {
        self.audit
    }
}

/// 审计接口错误。
#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error(transparent)]
    Sql(#[from] dayudb_sql::Error),
}

pub type AuditResult<T> = std::result::Result<T, AuditError>;
