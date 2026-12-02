//! 存储后端契约。SQL 层只依赖本 crate，不接触具体 KV 实现。

use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::{Arc, Mutex};

pub use dayudb_encoding::next_prefix;

/// 存储层错误。SQLSTATE 由上层 SQL crate 映射。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("corrupted data: {0}")]
    Corruption(String),
    #[error("database is locked by another process")]
    LockConflict,
    #[error("transaction conflict, retry the transaction")]
    Conflict,
    #[error("deadlock detected")]
    Deadlock,
    #[error("lock wait timeout")]
    LockTimeout,
    #[error("unsupported storage operation: {0}")]
    Unsupported(String),
}

impl From<dayudb_encoding::Error> for Error {
    fn from(value: dayudb_encoding::Error) -> Self {
        Error::Corruption(value.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// 迭代器返回的键值对。
pub type KvPair = (Vec<u8>, Vec<u8>);
pub type KeyIter<'a> = Box<dyn Iterator<Item = Result<KvPair>> + 'a>;

/// 半开区间 `[start, end)`。
#[derive(Debug, Clone)]
pub struct KeyRange {
    pub start: Bound<Vec<u8>>,
    pub end: Bound<Vec<u8>>,
}

impl KeyRange {
    #[must_use]
    pub fn all() -> Self {
        Self {
            start: Bound::Unbounded,
            end: Bound::Unbounded,
        }
    }

    #[must_use]
    pub fn prefix(prefix: &[u8]) -> Self {
        let start = Bound::Included(prefix.to_vec());
        let end = match next_prefix(prefix) {
            Some(upper) => Bound::Excluded(upper),
            None => Bound::Unbounded,
        };
        Self { start, end }
    }
}

#[must_use]
pub fn range_contains(range: &KeyRange, key: &[u8]) -> bool {
    let after_start = match &range.start {
        Bound::Unbounded => true,
        Bound::Included(start) => key >= start.as_slice(),
        Bound::Excluded(start) => key > start.as_slice(),
    };
    let before_end = match &range.end {
        Bound::Unbounded => true,
        Bound::Included(end) => key <= end.as_slice(),
        Bound::Excluded(end) => key < end.as_slice(),
    };
    after_start && before_end
}

/// 只读事务 / 快照。
pub trait ReadTransaction {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>>;
    fn scan(&self, range: KeyRange) -> Result<KeyIter<'_>>;
    fn scan_reverse(&self, range: KeyRange) -> Result<KeyIter<'_>>;

    fn scan_prefix(&self, prefix: &[u8]) -> Result<KeyIter<'_>> {
        self.scan(KeyRange::prefix(prefix))
    }

    fn scan_prefix_reverse(&self, prefix: &[u8]) -> Result<KeyIter<'_>> {
        self.scan_reverse(KeyRange::prefix(prefix))
    }
}

/// 读写事务。`commit`/`rollback` 消费事务对象。
pub trait WriteTransaction: ReadTransaction {
    fn set(&mut self, key: &[u8], value: &[u8]) -> Result<()>;
    fn delete(&mut self, key: &[u8]) -> Result<()>;
    fn as_read(&self) -> &dyn ReadTransaction;
    /// 获取行/键级锁。默认实现为空（测试后端不需要）。
    fn lock(&mut self, _key: &[u8], _exclusive: bool) -> Result<()> {
        Ok(())
    }

    /// 非阻塞行/键级锁；被其他事务持有时返回 `false`。
    fn try_lock(&mut self, _key: &[u8], _exclusive: bool) -> Result<bool> {
        Ok(true)
    }

    /// 按表级锁模式加锁；默认退化为共享/排他二值。
    fn lock_mode(&mut self, key: &[u8], mode: LockMode) -> Result<()> {
        self.lock(key, !mode.is_shared())
    }

    /// 按表级锁模式非阻塞加锁；默认退化为共享/排他二值。
    fn try_lock_mode(&mut self, key: &[u8], mode: LockMode) -> Result<bool> {
        self.try_lock(key, !mode.is_shared())
    }

    /// 语句级快照刷新（READ COMMITTED）；默认 no-op。
    fn refresh_snapshot(&mut self) -> Result<()> {
        Ok(())
    }

    /// 覆盖本事务提交时的持久化强度；默认沿用引擎配置。
    fn set_durability(&mut self, _durability: Durability) {}

    /// 读「最新已提交值」，绕过事务自己的快照，但包含本事务未提交的写入。
    ///
    /// 约束校验（唯一、外键）必须看到最新已提交数据：否则 `REPEATABLE READ`
    /// 下两个事务会各自基于旧快照通过检查，提交后破坏约束。默认实现退化为快照读
    /// （`MemoryEngine` 等测试后端需要显式覆盖）。
    fn get_latest(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.get(key)
    }

    /// 读「最新已提交范围」（含本事务未提交写入）。语义同 [`WriteTransaction::get_latest`]。
    fn scan_latest(&self, range: KeyRange) -> Result<Vec<KvPair>> {
        self.scan(range)?.collect()
    }

    fn commit(self: Box<Self>) -> Result<()>;
    fn rollback(self: Box<Self>);
}

/// 表级锁模式（PostgreSQL 的 8 种）。
///
/// 行锁只用 `Share`（共享）与 `AccessExclusive`（排他）；表锁按 PostgreSQL 冲突矩阵。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    AccessShare,
    RowShare,
    RowExclusive,
    ShareUpdateExclusive,
    Share,
    ShareRowExclusive,
    Exclusive,
    AccessExclusive,
}

impl LockMode {
    /// 共享/排他二分（行锁与内部串行化锁使用）。
    #[must_use]
    pub fn is_shared(self) -> bool {
        matches!(self, LockMode::AccessShare | LockMode::RowShare)
    }

    /// 与已持有模式是否冲突（对称，见 PostgreSQL `Table 13.2`）。
    #[must_use]
    pub fn conflicts_with(self, held: LockMode) -> bool {
        use LockMode::*;
        match held {
            AccessShare => matches!(self, AccessExclusive),
            RowShare => matches!(self, Exclusive | AccessExclusive),
            RowExclusive => matches!(
                self,
                Share | ShareRowExclusive | Exclusive | AccessExclusive
            ),
            ShareUpdateExclusive => matches!(
                self,
                ShareUpdateExclusive | Share | ShareRowExclusive | Exclusive | AccessExclusive
            ),
            Share => matches!(
                self,
                RowExclusive
                    | ShareUpdateExclusive
                    | ShareRowExclusive
                    | Exclusive
                    | AccessExclusive
            ),
            ShareRowExclusive => matches!(
                self,
                RowExclusive
                    | ShareUpdateExclusive
                    | Share
                    | ShareRowExclusive
                    | Exclusive
                    | AccessExclusive
            ),
            Exclusive => matches!(
                self,
                RowShare
                    | RowExclusive
                    | ShareUpdateExclusive
                    | Share
                    | ShareRowExclusive
                    | Exclusive
                    | AccessExclusive
            ),
            AccessExclusive => true,
        }
    }
}

/// 持久化强度。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Durability {
    /// 提交后 fsync，掉电不丢已提交事务。
    #[default]
    Sync,
    /// 只写 journal 缓冲，性能优先。
    Buffered,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EngineOptions {
    pub durability: Durability,
}

/// 存储引擎工厂。
pub trait Engine: Send + Sync {
    fn begin_read(&self) -> Result<Box<dyn ReadTransaction>>;
    fn begin_write(&self) -> Result<Box<dyn WriteTransaction>>;
    fn flush(&self) -> Result<()>;
}

// ---------------------------------------------------------------------------
// 内存实现：只用于测试，提供与生产后端相同的事务语义。
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct MemoryEngine {
    data: Arc<Mutex<BTreeMap<Vec<u8>, Vec<u8>>>>,
}

impl MemoryEngine {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Engine for MemoryEngine {
    fn begin_read(&self) -> Result<Box<dyn ReadTransaction>> {
        let snapshot = self.data.lock().expect("memory engine poisoned").clone();
        Ok(Box::new(MemoryTxn {
            base: snapshot,
            writes: BTreeMap::new(),
            engine: Arc::clone(&self.data),
            writable: false,
        }))
    }

    fn begin_write(&self) -> Result<Box<dyn WriteTransaction>> {
        let snapshot = self.data.lock().expect("memory engine poisoned").clone();
        Ok(Box::new(MemoryTxn {
            base: snapshot,
            writes: BTreeMap::new(),
            engine: Arc::clone(&self.data),
            writable: true,
        }))
    }

    fn flush(&self) -> Result<()> {
        Ok(())
    }
}

struct MemoryTxn {
    base: BTreeMap<Vec<u8>, Vec<u8>>,
    writes: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    engine: Arc<Mutex<BTreeMap<Vec<u8>, Vec<u8>>>>,
    writable: bool,
}

impl MemoryTxn {
    fn merged(&self) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let mut merged = self.base.clone();
        for (key, value) in &self.writes {
            match value {
                Some(value) => {
                    merged.insert(key.clone(), value.clone());
                }
                None => {
                    merged.remove(key);
                }
            }
        }
        merged
    }
}

impl ReadTransaction for MemoryTxn {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        if let Some(value) = self.writes.get(key) {
            return Ok(value.clone());
        }
        Ok(self.base.get(key).cloned())
    }

    fn scan(&self, range: KeyRange) -> Result<KeyIter<'_>> {
        let pairs: Vec<Result<KvPair>> = self
            .merged()
            .into_iter()
            .filter(|(key, _)| range_contains(&range, key))
            .map(Ok)
            .collect();
        Ok(Box::new(pairs.into_iter()))
    }

    fn scan_reverse(&self, range: KeyRange) -> Result<KeyIter<'_>> {
        let pairs: Vec<Result<KvPair>> = self
            .merged()
            .into_iter()
            .rev()
            .filter(|(key, _)| range_contains(&range, key))
            .map(Ok)
            .collect();
        Ok(Box::new(pairs.into_iter()))
    }
}

impl WriteTransaction for MemoryTxn {
    fn set(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        assert!(self.writable, "read transaction cannot write");
        self.writes.insert(key.to_vec(), Some(value.to_vec()));
        Ok(())
    }

    fn delete(&mut self, key: &[u8]) -> Result<()> {
        assert!(self.writable, "read transaction cannot write");
        self.writes.insert(key.to_vec(), None);
        Ok(())
    }

    fn as_read(&self) -> &dyn ReadTransaction {
        self
    }

    fn get_latest(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        if let Some(value) = self.writes.get(key) {
            return Ok(value.clone());
        }
        Ok(self
            .engine
            .lock()
            .expect("memory engine poisoned")
            .get(key)
            .cloned())
    }

    fn scan_latest(&self, range: KeyRange) -> Result<Vec<KvPair>> {
        let mut merged = self.engine.lock().expect("memory engine poisoned").clone();
        for (key, value) in &self.writes {
            match value {
                Some(value) => {
                    merged.insert(key.clone(), value.clone());
                }
                None => {
                    merged.remove(key);
                }
            }
        }
        Ok(merged
            .into_iter()
            .filter(|(key, _)| range_contains(&range, key))
            .collect())
    }

    fn commit(self: Box<Self>) -> Result<()> {
        assert!(self.writable, "read transaction cannot commit");
        let mut data = self.engine.lock().expect("memory engine poisoned");
        for (key, value) in self.writes {
            match value {
                Some(value) => {
                    data.insert(key, value);
                }
                None => {
                    data.remove(&key);
                }
            }
        }
        Ok(())
    }

    fn rollback(self: Box<Self>) {
        // 写入只存在于本地缓冲，drop 即回滚。
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_makes_data_visible() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        tx.set(b"k", b"v").unwrap();
        tx.commit().unwrap();

        let read = engine.begin_read().unwrap();
        assert_eq!(read.get(b"k").unwrap().as_deref(), Some(b"v".as_slice()));
    }

    #[test]
    fn rollback_hides_writes() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        tx.set(b"k", b"v").unwrap();
        tx.rollback();

        let read = engine.begin_read().unwrap();
        assert!(read.get(b"k").unwrap().is_none());
    }

    #[test]
    fn read_your_writes() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        tx.set(b"k", b"v").unwrap();
        assert_eq!(tx.get(b"k").unwrap().as_deref(), Some(b"v".as_slice()));
        tx.rollback();
    }

    #[test]
    fn prefix_scan_is_ordered() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        tx.set(b"t/1", b"a").unwrap();
        tx.set(b"t/2", b"b").unwrap();
        tx.set(b"u/1", b"c").unwrap();
        tx.commit().unwrap();

        let read = engine.begin_read().unwrap();
        let rows: Vec<_> = read
            .scan_prefix(b"t/")
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                (b"t/1".to_vec(), b"a".to_vec()),
                (b"t/2".to_vec(), b"b".to_vec())
            ]
        );
    }

    #[test]
    fn reverse_scan_is_descending() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        for i in 1..=3 {
            tx.set(format!("t/{i}").as_bytes(), b"x").unwrap();
        }
        tx.commit().unwrap();

        let read = engine.begin_read().unwrap();
        let keys: Vec<_> = read
            .scan_prefix_reverse(b"t/")
            .unwrap()
            .map(|r| r.unwrap().0)
            .collect();
        assert_eq!(
            keys,
            vec![b"t/3".to_vec(), b"t/2".to_vec(), b"t/1".to_vec()]
        );
    }
}
