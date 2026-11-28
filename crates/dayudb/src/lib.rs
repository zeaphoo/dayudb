//! dayudb 嵌入式 API 门面：装配 Fjall 存储、SQL 会话与事务。
//!
//! 服务端形态将复用同一 `Session`，因此这里是两种部署方式的共同入口。

mod backup;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dayudb_storage::{Durability, Engine, EngineOptions};
use dayudb_storage_fjall::FjallEngine;

pub use backup::{apply_changes, changes, current_csn, dump, restore, BackupError};

/// `e:<enum>` / `d:<domain>` → 用于 SQL 的类型名。
#[must_use]
pub fn quote_type_name(reference: &str) -> String {
    reference
        .split_once(':')
        .map_or(reference, |(_, name)| name)
        .to_string()
}
pub use dayudb_catalog::{ChangeEntry, ColumnType};
pub use dayudb_sql::value::{
    parse_bytea, parse_date, parse_interval, parse_numeric, parse_time, parse_timestamp,
};
pub use dayudb_sql::{ColumnInfo, Error, LockManager, QueryResult, Session, Value};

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
}

impl Default for Options {
    fn default() -> Self {
        Self {
            durability: Durability::Sync,
        }
    }
}

/// 一个已打开的数据库。克隆句柄共享同一个引擎。
#[derive(Clone)]
pub struct Database {
    engine: Arc<dyn Engine>,
    locks: Arc<LockManager>,
    path: PathBuf,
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
        Ok(Self {
            engine: Arc::new(engine),
            locks: Arc::new(LockManager::new()),
            path,
        })
    }

    #[must_use]
    pub fn connect(&self) -> Session {
        Session::with_lock_manager(Arc::clone(&self.engine), Arc::clone(&self.locks))
    }

    /// 以指定角色连接；权限判定基于该角色。
    #[must_use]
    pub fn connect_as(&self, user: impl Into<String>) -> Session {
        let mut session =
            Session::with_lock_manager(Arc::clone(&self.engine), Arc::clone(&self.locks));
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
}
