//! Fjall 适配器：dayudb 唯一的生产存储后端。
//!
//! 使用 Fjall 的乐观事务（`OptimisticTxDatabase`），因为它的 `WriteTransaction`
//! 是自持有（owned）的，可以跨语句保存在 Session 中；`SingleWriterTxDatabase`
//! 的事务借用了写锁 guard，无法满足这一契约。

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use dayudb_storage::{
    Durability, Engine, EngineOptions, Error, KeyIter, KeyRange, KvPair, ReadTransaction, Result,
    WriteTransaction,
};
use fjall::{
    KeyspaceCreateOptions, OptimisticTxDatabase, OptimisticTxKeyspace, OptimisticWriteTx,
    PersistMode, Readable, Snapshot,
};

const KEYSPACE: &str = "data";

pub struct FjallEngine {
    db: OptimisticTxDatabase,
    keyspace: OptimisticTxKeyspace,
    durability: Durability,
    gate: Arc<PersistGate>,
}

impl FjallEngine {
    pub fn open(path: impl AsRef<Path>, options: EngineOptions) -> Result<Self> {
        let db = OptimisticTxDatabase::builder(path)
            .open()
            .map_err(map_err)?;
        let keyspace = db
            .keyspace(KEYSPACE, KeyspaceCreateOptions::default)
            .map_err(map_err)?;
        Ok(Self {
            db,
            keyspace,
            durability: options.durability,
            gate: Arc::new(PersistGate::new()),
        })
    }

    /// 实际执行的 `persist` 次数（诊断/测试批量提交用）。
    #[must_use]
    pub fn persist_calls(&self) -> u64 {
        self.gate.calls()
    }

    fn persist(&self) -> Result<()> {
        persist(&self.db, &self.gate, self.durability)
    }
}

fn persist(db: &OptimisticTxDatabase, gate: &PersistGate, durability: Durability) -> Result<()> {
    match durability {
        Durability::Sync => gate.sync(|| {
            db.persist(PersistMode::SyncAll)
                .map_err(|error| std::io::Error::other(error.to_string()))
        }),
        Durability::Buffered => db
            .persist(PersistMode::Buffer)
            .map_err(|error| Error::Io(std::io::Error::other(error.to_string()))),
    }
}

/// 组提交：并发提交共享一次 `persist(SyncAll)`。
///
/// 领导者记录开始持久化时的 generation；只有 generation ≤ 该值的提交才在这次 fsync 中
/// 被确认（期间新到的提交等待下一轮），因此不会把未落盘的数据误报为已持久化。
struct PersistGate {
    state: Mutex<PersistState>,
    wake: Condvar,
    calls: AtomicU64,
}

#[derive(Default)]
struct PersistState {
    in_progress: bool,
    generation: u64,
    persisted: u64,
    error: Option<String>,
}

impl PersistGate {
    fn new() -> Self {
        Self {
            state: Mutex::new(PersistState::default()),
            wake: Condvar::new(),
            calls: AtomicU64::new(0),
        }
    }

    fn calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }

    fn sync<F>(&self, persist: F) -> Result<()>
    where
        F: Fn() -> std::io::Result<()>,
    {
        let mut state = self.state.lock().expect("persist gate poisoned");
        let request = state.generation + 1;
        state.generation = request;
        loop {
            if !state.in_progress {
                state.in_progress = true;
                let target = state.generation;
                drop(state);
                self.calls.fetch_add(1, Ordering::Relaxed);
                if let Some(delay) = test_persist_delay() {
                    std::thread::sleep(delay);
                }
                let result = persist();
                let mut state = self.state.lock().expect("persist gate poisoned");
                state.in_progress = false;
                match &result {
                    Ok(()) => {
                        state.persisted = target;
                        state.error = None;
                    }
                    Err(error) => state.error = Some(error.to_string()),
                }
                self.wake.notify_all();
                return result.map_err(Error::Io);
            }
            if state.persisted >= request {
                return Ok(());
            }
            if let Some(error) = state.error.clone() {
                return Err(Error::Io(std::io::Error::other(error)));
            }
            let (guard, _) = self
                .wake
                .wait_timeout(state, Duration::from_millis(100))
                .expect("persist gate poisoned");
            state = guard;
        }
    }
}

fn test_persist_delay() -> Option<Duration> {
    std::env::var("DAYUDB_TEST_PERSIST_DELAY_MS")
        .ok()?
        .parse::<u64>()
        .ok()
        .filter(|millis| *millis > 0)
        .map(Duration::from_millis)
}

impl Engine for FjallEngine {
    fn begin_read(&self) -> Result<Box<dyn ReadTransaction>> {
        Ok(Box::new(FjallRead {
            snapshot: self.db.read_tx(),
            keyspace: self.keyspace.clone(),
        }))
    }

    fn begin_write(&self) -> Result<Box<dyn WriteTransaction>> {
        let tx = self.db.write_tx().map_err(map_err)?;
        Ok(Box::new(FjallWrite {
            tx: Some(tx),
            keyspace: self.keyspace.clone(),
            db: self.db.clone(),
            durability: self.durability,
            durability_override: None,
            gate: Arc::clone(&self.gate),
        }))
    }

    fn flush(&self) -> Result<()> {
        self.persist()
    }
}

struct FjallRead {
    snapshot: Snapshot,
    keyspace: OptimisticTxKeyspace,
}

impl ReadTransaction for FjallRead {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Readable::get(&self.snapshot, &self.keyspace, key)
            .map(|value| value.map(|value| value.to_vec()))
            .map_err(map_err)
    }

    fn scan(&self, range: KeyRange) -> Result<KeyIter<'_>> {
        Ok(collect_iter(Readable::range(
            &self.snapshot,
            &self.keyspace,
            (range.start, range.end),
        )))
    }

    fn scan_reverse(&self, range: KeyRange) -> Result<KeyIter<'_>> {
        Ok(collect_iter(
            Readable::range(&self.snapshot, &self.keyspace, (range.start, range.end)).rev(),
        ))
    }
}

struct FjallWrite {
    tx: Option<OptimisticWriteTx>,
    keyspace: OptimisticTxKeyspace,
    db: OptimisticTxDatabase,
    durability: Durability,
    /// `SET synchronous_commit` 的事务级覆盖。
    durability_override: Option<Durability>,
    gate: Arc<PersistGate>,
}

impl FjallWrite {
    fn tx(&self) -> &OptimisticWriteTx {
        self.tx.as_ref().expect("transaction already finished")
    }

    fn tx_mut(&mut self) -> &mut OptimisticWriteTx {
        self.tx.as_mut().expect("transaction already finished")
    }

    fn persist(&self) -> Result<()> {
        persist(
            &self.db,
            &self.gate,
            self.durability_override.unwrap_or(self.durability),
        )
    }
}

impl ReadTransaction for FjallWrite {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Readable::get(self.tx(), &self.keyspace, key)
            .map(|value| value.map(|value| value.to_vec()))
            .map_err(map_err)
    }

    fn scan(&self, range: KeyRange) -> Result<KeyIter<'_>> {
        Ok(collect_iter(Readable::range(
            self.tx(),
            &self.keyspace,
            (range.start, range.end),
        )))
    }

    fn scan_reverse(&self, range: KeyRange) -> Result<KeyIter<'_>> {
        Ok(collect_iter(
            Readable::range(self.tx(), &self.keyspace, (range.start, range.end)).rev(),
        ))
    }
}

impl WriteTransaction for FjallWrite {
    fn set(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        let keyspace = self.keyspace.clone();
        self.tx_mut()
            .insert(&keyspace, key.to_vec(), value.to_vec());
        Ok(())
    }

    fn delete(&mut self, key: &[u8]) -> Result<()> {
        let keyspace = self.keyspace.clone();
        self.tx_mut().remove(&keyspace, key.to_vec());
        Ok(())
    }

    fn as_read(&self) -> &dyn ReadTransaction {
        self
    }

    fn set_durability(&mut self, durability: Durability) {
        self.durability_override = Some(durability);
    }

    fn commit(mut self: Box<Self>) -> Result<()> {
        let tx = self.tx.take().expect("transaction already finished");
        match tx.commit().map_err(map_err)? {
            Ok(()) => {}
            Err(_conflict) => return Err(Error::Conflict),
        }

        self.persist()?;

        if std::env::var_os("DAYUDB_CRASH_AFTER_COMMIT").is_some() {
            std::process::abort();
        }
        Ok(())
    }

    fn rollback(mut self: Box<Self>) {
        if let Some(tx) = self.tx.take() {
            tx.rollback();
        }
    }
}

fn collect_iter<I>(iter: I) -> KeyIter<'static>
where
    I: Iterator<Item = fjall::Guard> + 'static,
{
    Box::new(iter.map(|guard| {
        guard
            .into_inner()
            .map(|(key, value)| (key.to_vec(), value.to_vec()) as KvPair)
            .map_err(map_err)
    }))
}

fn map_err(error: fjall::Error) -> Error {
    match error {
        fjall::Error::Locked => Error::LockConflict,
        fjall::Error::Io(error) => Error::Io(error),
        other => Error::Corruption(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        {
            let engine = FjallEngine::open(dir.path(), EngineOptions::default()).unwrap();
            let mut tx = engine.begin_write().unwrap();
            tx.set(b"k", b"v").unwrap();
            tx.commit().unwrap();
        }
        {
            let engine = FjallEngine::open(dir.path(), EngineOptions::default()).unwrap();
            let read = engine.begin_read().unwrap();
            assert_eq!(read.get(b"k").unwrap().as_deref(), Some(b"v".as_slice()));
        }
    }

    #[test]
    fn rollback_is_not_visible() {
        let dir = tempfile::tempdir().unwrap();
        let engine = FjallEngine::open(dir.path(), EngineOptions::default()).unwrap();
        let mut tx = engine.begin_write().unwrap();
        tx.set(b"k", b"v").unwrap();
        tx.rollback();

        let read = engine.begin_read().unwrap();
        assert!(read.get(b"k").unwrap().is_none());
    }

    #[test]
    fn read_your_writes_and_snapshot_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let engine = FjallEngine::open(dir.path(), EngineOptions::default()).unwrap();

        let mut tx = engine.begin_write().unwrap();
        tx.set(b"k", b"v").unwrap();
        assert_eq!(tx.get(b"k").unwrap().as_deref(), Some(b"v".as_slice()));

        let read = engine.begin_read().unwrap();
        assert!(read.get(b"k").unwrap().is_none());

        tx.commit().unwrap();
        let read = engine.begin_read().unwrap();
        assert_eq!(read.get(b"k").unwrap().as_deref(), Some(b"v".as_slice()));
    }

    #[test]
    fn prefix_and_reverse_scan() {
        let dir = tempfile::tempdir().unwrap();
        let engine = FjallEngine::open(dir.path(), EngineOptions::default()).unwrap();
        let mut tx = engine.begin_write().unwrap();
        for i in 1..=3 {
            tx.set(format!("t/{i}").as_bytes(), b"x").unwrap();
        }
        tx.commit().unwrap();

        let read = engine.begin_read().unwrap();
        let keys: Vec<_> = read
            .scan_prefix(b"t/")
            .unwrap()
            .map(|r| r.unwrap().0)
            .collect();
        assert_eq!(
            keys,
            vec![b"t/1".to_vec(), b"t/2".to_vec(), b"t/3".to_vec()]
        );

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

    #[test]
    fn concurrent_commits_share_persist() {
        use std::sync::{Arc, Barrier};

        std::env::set_var("DAYUDB_TEST_PERSIST_DELAY_MS", "25");
        let dir = tempfile::tempdir().unwrap();
        let engine = Arc::new(FjallEngine::open(dir.path(), EngineOptions::default()).unwrap());
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::new();
        for thread in 0..8u32 {
            let engine = Arc::clone(&engine);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for index in 0..5u32 {
                    let mut tx = engine.begin_write().unwrap();
                    tx.set(format!("k/{thread}/{index}").as_bytes(), b"v")
                        .unwrap();
                    tx.commit().unwrap();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let calls = engine.persist_calls();
        std::env::remove_var("DAYUDB_TEST_PERSIST_DELAY_MS");
        assert!(
            calls < 40,
            "expected group commit, got {calls} persists for 40 commits"
        );

        // 所有提交都必须真实落盘。
        drop(engine);
        let engine = FjallEngine::open(dir.path(), EngineOptions::default()).unwrap();
        let read = engine.begin_read().unwrap();
        for thread in 0..8u32 {
            for index in 0..5u32 {
                assert!(read
                    .get(format!("k/{thread}/{index}").as_bytes())
                    .unwrap()
                    .is_some());
            }
        }
    }

    #[test]
    fn lock_conflict_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let _first = FjallEngine::open(dir.path(), EngineOptions::default()).unwrap();
        let second = FjallEngine::open(dir.path(), EngineOptions::default());
        assert!(matches!(second, Err(Error::LockConflict)));
    }
}
