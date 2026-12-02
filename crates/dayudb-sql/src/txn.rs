use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use dayudb_storage::{
    Durability, Engine, Error, KeyIter, KeyRange, KvPair, LockMode, ReadTransaction, Result,
    WriteTransaction,
};

use crate::ast::Isolation;

/// 串行化「分配 CSN + 追加日志 + 提交」的临界区。
static COMMIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 行级锁管理器：进程内共享，嵌入式与服务端共用。
#[derive(Debug)]
pub struct LockManager {
    state: Mutex<LockState>,
    wake: Condvar,
    timeout: Mutex<Duration>,
    next_tx: Mutex<u64>,
    /// 活跃事务的开始时间，用于 `max_txn_age` 强制回滚。
    active: Mutex<HashMap<u64, Instant>>,
    max_age: Mutex<Option<Duration>>,
}

#[derive(Debug, Default)]
struct LockState {
    /// 每个键的持有者及其（最强的）锁模式。
    holders: HashMap<Vec<u8>, Vec<(u64, LockMode)>>,
    held_by: HashMap<u64, HashSet<Vec<u8>>>,
    waiting: HashMap<u64, Vec<u8>>,
    aborted: HashSet<u64>,
}

impl Default for LockManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LockManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(LockState::default()),
            wake: Condvar::new(),
            timeout: Mutex::new(Duration::from_secs(5)),
            next_tx: Mutex::new(1),
            active: Mutex::new(HashMap::new()),
            max_age: Mutex::new(None),
        }
    }

    pub fn set_timeout(&self, timeout: Duration) {
        *self.timeout.lock().expect("lock timeout poisoned") = timeout;
    }

    /// 长事务上限；`None` 或零值表示不限制。超限的事务在下一条语句前被强制回滚。
    pub fn set_max_txn_age(&self, age: Option<Duration>) {
        *self.max_age.lock().expect("max txn age poisoned") = age.filter(|age| !age.is_zero());
    }

    /// 事务是否已超过 `max_txn_age`。
    #[must_use]
    pub fn expired(&self, tx: u64) -> bool {
        let Some(age) = *self.max_age.lock().expect("max txn age poisoned") else {
            return false;
        };
        self.active
            .lock()
            .expect("active txns poisoned")
            .get(&tx)
            .is_some_and(|started| started.elapsed() >= age)
    }

    /// 当前活跃事务数与最老事务的持续时间（监控/诊断用）。
    #[must_use]
    pub fn active_transactions(&self) -> (usize, Option<Duration>) {
        let active = self.active.lock().expect("active txns poisoned");
        let oldest = active.values().map(Instant::elapsed).max();
        (active.len(), oldest)
    }

    fn allocate(&self) -> u64 {
        let mut next = self.next_tx.lock().expect("lock tx counter poisoned");
        let id = *next;
        *next += 1;
        drop(next);
        self.active
            .lock()
            .expect("active txns poisoned")
            .insert(id, Instant::now());
        id
    }

    fn acquire(&self, tx: u64, key: &[u8], exclusive: bool) -> Result<()> {
        // 行锁与内部串行化锁：共享 → Share，排他 → AccessExclusive（互相冲突）。
        let mode = if exclusive {
            LockMode::AccessExclusive
        } else {
            LockMode::Share
        };
        self.acquire_mode(tx, key, mode)
    }

    fn acquire_mode(&self, tx: u64, key: &[u8], mode: LockMode) -> Result<()> {
        let timeout = *self.timeout.lock().expect("lock timeout poisoned");
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().expect("lock state poisoned");

        loop {
            if state.aborted.remove(&tx) {
                state.waiting.remove(&tx);
                return Err(Error::Deadlock);
            }
            if compatible(&state, key, tx, mode) {
                add_holder(&mut state, tx, key, mode);
                state.waiting.remove(&tx);
                return Ok(());
            }

            state.waiting.insert(tx, key.to_vec());
            if let Some(victim) = detect_deadlock(&mut state, tx) {
                state.aborted.insert(victim);
                state.waiting.remove(&victim);
                self.wake.notify_all();
                if victim == tx {
                    return Err(Error::Deadlock);
                }
            }

            let now = Instant::now();
            if now >= deadline {
                state.waiting.remove(&tx);
                return Err(Error::LockTimeout);
            }
            let (guard, result) = self
                .wake
                .wait_timeout(state, deadline - now)
                .expect("lock state poisoned");
            state = guard;
            if result.timed_out() {
                state.waiting.remove(&tx);
                return Err(Error::LockTimeout);
            }
        }
    }

    /// 非阻塞加锁：冲突时返回 `false`，不等待。
    fn try_acquire(&self, tx: u64, key: &[u8], exclusive: bool) -> Result<bool> {
        let mode = if exclusive {
            LockMode::AccessExclusive
        } else {
            LockMode::Share
        };
        self.try_acquire_mode(tx, key, mode)
    }

    fn try_acquire_mode(&self, tx: u64, key: &[u8], mode: LockMode) -> Result<bool> {
        let mut state = self.state.lock().expect("lock state poisoned");
        if state.aborted.remove(&tx) {
            return Err(Error::Deadlock);
        }
        if compatible(&state, key, tx, mode) {
            add_holder(&mut state, tx, key, mode);
            return Ok(true);
        }
        Ok(false)
    }

    fn release_all(&self, tx: u64) {
        let mut state = self.state.lock().expect("lock state poisoned");
        if let Some(keys) = state.held_by.remove(&tx) {
            for key in keys {
                if let Some(holders) = state.holders.get_mut(&key) {
                    holders.retain(|(owner, _)| *owner != tx);
                    if holders.is_empty() {
                        state.holders.remove(&key);
                    }
                }
            }
        }
        state.waiting.remove(&tx);
        state.aborted.remove(&tx);
        drop(state);
        self.active
            .lock()
            .expect("active txns poisoned")
            .remove(&tx);
        self.wake.notify_all();
    }
}

fn compatible(state: &LockState, key: &[u8], tx: u64, mode: LockMode) -> bool {
    let Some(holders) = state.holders.get(key) else {
        return true;
    };
    holders
        .iter()
        .all(|(owner, held)| *owner == tx || !mode.conflicts_with(*held))
}

fn add_holder(state: &mut LockState, tx: u64, key: &[u8], mode: LockMode) {
    let entry = state.holders.entry(key.to_vec()).or_default();
    if let Some(existing) = entry.iter_mut().find(|(owner, _)| *owner == tx) {
        // 同一事务重复加锁：保留更强的模式（PG：持有多个锁等价于持有其并集）。
        if strength(mode) > strength(existing.1) {
            existing.1 = mode;
        }
    } else {
        entry.push((tx, mode));
    }
    state.held_by.entry(tx).or_default().insert(key.to_vec());
}

/// 模式强度排序（用于同一事务的锁升级）。
fn strength(mode: LockMode) -> u8 {
    match mode {
        LockMode::AccessShare => 0,
        LockMode::RowShare => 1,
        LockMode::RowExclusive => 2,
        LockMode::ShareUpdateExclusive => 3,
        LockMode::Share => 4,
        LockMode::ShareRowExclusive => 5,
        LockMode::Exclusive => 6,
        LockMode::AccessExclusive => 7,
    }
}

fn detect_deadlock(state: &mut LockState, requester: u64) -> Option<u64> {
    fn dfs(
        state: &LockState,
        current: u64,
        requester: u64,
        visited: &mut HashSet<u64>,
        path: &mut Vec<u64>,
    ) -> Option<Vec<u64>> {
        if current == requester && !path.is_empty() {
            return Some(path.clone());
        }
        if !visited.insert(current) {
            return None;
        }
        path.push(current);
        if let Some(key) = state.waiting.get(&current) {
            if let Some(holders) = state.holders.get(key) {
                for (holder, _) in holders {
                    if let Some(found) = dfs(state, *holder, requester, visited, path) {
                        return Some(found);
                    }
                }
            }
        }
        path.pop();
        None
    }

    let mut visited = HashSet::new();
    let mut path = Vec::new();
    let cycle = dfs(state, requester, requester, &mut visited, &mut path)?;
    cycle.into_iter().max()
}

type Savepoint = (
    String,
    BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    BTreeMap<Vec<u8>, Option<Vec<u8>>>,
);

/// 写缓冲事务：RC 用语句级快照，RR 用事务级快照；提交时一次性应用。
pub struct BufferedTxn {
    engine: Arc<dyn Engine>,
    snapshot: Box<dyn ReadTransaction>,
    writes: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    before: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    locks: Arc<LockManager>,
    tx_id: u64,
    isolation: Isolation,
    savepoints: Vec<Savepoint>,
    finished: bool,
    started: bool,
    /// `SET synchronous_commit = off` 时为 false：提交只写缓冲，不 fsync。
    synchronous_commit: bool,
}

impl BufferedTxn {
    pub fn new(
        engine: Arc<dyn Engine>,
        locks: Arc<LockManager>,
        isolation: Isolation,
    ) -> Result<Self> {
        let snapshot = engine.begin_read()?;
        let tx_id = locks.allocate();
        Ok(Self {
            engine,
            snapshot,
            writes: BTreeMap::new(),
            before: BTreeMap::new(),
            locks,
            tx_id,
            isolation,
            savepoints: Vec::new(),
            finished: false,
            started: false,
            synchronous_commit: true,
        })
    }

    #[must_use]
    pub fn tx_id(&self) -> u64 {
        self.tx_id
    }

    /// 设置提交时是否要求 fsync；只影响本事务。
    pub fn set_synchronous_commit(&mut self, enabled: bool) {
        self.synchronous_commit = enabled;
    }

    /// 非阻塞行锁；被其他事务持有时返回 `false`。
    pub fn try_lock(&mut self, key: &[u8], exclusive: bool) -> Result<bool> {
        self.locks.try_acquire(self.tx_id, key, exclusive)
    }

    pub fn set_isolation(&mut self, isolation: Isolation) -> Result<()> {
        if self.started {
            return Err(Error::Unsupported(
                "cannot change isolation level after the transaction started".into(),
            ));
        }
        self.isolation = isolation;
        Ok(())
    }

    /// READ COMMITTED 在每条语句前刷新语句级快照。
    pub fn refresh_snapshot(&mut self) -> Result<()> {
        if self.isolation == Isolation::ReadCommitted {
            self.snapshot = self.engine.begin_read()?;
        }
        Ok(())
    }

    pub fn mark_started(&mut self) {
        self.started = true;
    }

    pub fn savepoint(&mut self, name: &str) {
        let snapshot = (name.to_string(), self.writes.clone(), self.before.clone());
        if let Some(existing) = self.savepoints.iter_mut().find(|(item, _, _)| item == name) {
            *existing = snapshot;
        } else {
            self.savepoints.push(snapshot);
        }
    }

    pub fn rollback_to(&mut self, name: &str) -> Result<()> {
        let position = self
            .savepoints
            .iter()
            .rposition(|(item, _, _)| item == name)
            .ok_or_else(|| Error::Unsupported(format!("savepoint \"{name}\" does not exist")))?;
        let (_, writes, before) = self.savepoints[position].clone();
        self.writes = writes;
        self.before = before;
        // 保留该保存点，允许重复回滚（PostgreSQL 行为）
        self.savepoints.truncate(position + 1);
        Ok(())
    }

    pub fn release_savepoint(&mut self, name: &str) -> Result<()> {
        let position = self
            .savepoints
            .iter()
            .rposition(|(item, _, _)| item == name)
            .ok_or_else(|| Error::Unsupported(format!("savepoint \"{name}\" does not exist")))?;
        self.savepoints.remove(position);
        Ok(())
    }

    pub fn commit(self) -> Result<()> {
        self.commit_inner()
    }

    pub fn rollback(mut self) {
        self.rollback_inner();
    }

    fn merged_scan(&self, range: &KeyRange) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut merged: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
        if let Ok(items) = self.snapshot.scan(range.clone()) {
            for item in items.flatten() {
                merged.insert(item.0, item.1);
            }
        }
        for (key, value) in &self.writes {
            match value {
                Some(value) => {
                    if dayudb_storage::range_contains(range, key) {
                        merged.insert(key.clone(), value.clone());
                    }
                }
                None => {
                    merged.remove(key);
                }
            }
        }
        merged.into_iter().collect()
    }

    /// 最新已提交范围 + 本事务写入。约束校验专用：不推进事务快照。
    fn latest_scan(&self, range: &KeyRange) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let latest = self.engine.begin_read()?;
        let mut merged: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
        for item in latest.scan(range.clone())? {
            let (key, value) = item?;
            merged.insert(key, value);
        }
        for (key, value) in &self.writes {
            match value {
                Some(value) => {
                    if dayudb_storage::range_contains(range, key) {
                        merged.insert(key.clone(), value.clone());
                    }
                }
                None => {
                    merged.remove(key);
                }
            }
        }
        Ok(merged.into_iter().collect())
    }

    fn commit_inner(mut self) -> Result<()> {
        self.finished = true;
        let mut apply = self.engine.begin_write()?;
        apply.set_durability(if self.synchronous_commit {
            Durability::Sync
        } else {
            Durability::Buffered
        });

        // 变更日志与数据同事务提交：数据可见 ⇔ 日志存在。
        // CSN 分配与写入用同一把进程内锁串行化，保证日志顺序 == 提交顺序。
        //
        // REPEATABLE READ 的 before-image 校验放在临界区内：缩小「校验通过 → 别人提交 →
        // 自己覆盖」的窗口。存储层的乐观冲突检测（写集校验 → `Error::Conflict`）是兵底。
        let commit_guard = COMMIT_LOCK.lock().expect("commit lock poisoned");
        if self.isolation == Isolation::RepeatableRead {
            for (key, before) in &self.before {
                let current = apply.get(key)?;
                if current != *before {
                    drop(commit_guard);
                    self.locks.release_all(self.tx_id);
                    return Err(Error::Conflict);
                }
            }
        }

        for (key, value) in &self.writes {
            match value {
                Some(value) => apply.set(key, value)?,
                None => apply.delete(key)?,
            }
        }
        let csn = dayudb_catalog::allocate_csn(&*apply);
        if let Err(error) = dayudb_catalog::append_changes(&mut *apply, &self.writes, csn) {
            drop(commit_guard);
            self.locks.release_all(self.tx_id);
            return Err(Error::Corruption(format!(
                "cannot write change log: {error}"
            )));
        }
        let result = apply.commit();
        drop(commit_guard);
        self.locks.release_all(self.tx_id);
        result
    }

    fn rollback_inner(&mut self) {
        self.finished = true;
        self.writes.clear();
        self.before.clear();
        self.locks.release_all(self.tx_id);
    }
}

impl Drop for BufferedTxn {
    fn drop(&mut self) {
        if !self.finished {
            self.locks.release_all(self.tx_id);
        }
    }
}

impl ReadTransaction for BufferedTxn {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        if let Some(value) = self.writes.get(key) {
            return Ok(value.clone());
        }
        self.snapshot.get(key)
    }

    fn scan(&self, range: KeyRange) -> Result<KeyIter<'_>> {
        let pairs: Vec<Result<KvPair>> = self.merged_scan(&range).into_iter().map(Ok).collect();
        Ok(Box::new(pairs.into_iter()))
    }

    fn scan_reverse(&self, range: KeyRange) -> Result<KeyIter<'_>> {
        let pairs: Vec<Result<KvPair>> =
            self.merged_scan(&range).into_iter().rev().map(Ok).collect();
        Ok(Box::new(pairs.into_iter()))
    }
}

impl WriteTransaction for BufferedTxn {
    fn set(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        self.started = true;
        self.locks.acquire(self.tx_id, key, true)?;
        if !self.before.contains_key(key) {
            let before = self.snapshot.get(key)?;
            if self.isolation == Isolation::ReadCommitted
                && self.engine.begin_read()?.get(key)? != before
            {
                self.locks.release_all(self.tx_id);
                return Err(Error::Conflict);
            }
            self.before.insert(key.to_vec(), before);
        }
        self.writes.insert(key.to_vec(), Some(value.to_vec()));
        Ok(())
    }

    fn delete(&mut self, key: &[u8]) -> Result<()> {
        self.started = true;
        self.locks.acquire(self.tx_id, key, true)?;
        if !self.before.contains_key(key) {
            let before = self.snapshot.get(key)?;
            self.before.insert(key.to_vec(), before);
        }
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
        self.engine.begin_read()?.get(key)
    }

    fn scan_latest(&self, range: KeyRange) -> Result<Vec<KvPair>> {
        self.latest_scan(&range)
    }

    fn lock(&mut self, key: &[u8], exclusive: bool) -> Result<()> {
        self.locks.acquire(self.tx_id, key, exclusive)
    }

    fn try_lock(&mut self, key: &[u8], exclusive: bool) -> Result<bool> {
        self.locks.try_acquire(self.tx_id, key, exclusive)
    }

    fn lock_mode(&mut self, key: &[u8], mode: LockMode) -> Result<()> {
        self.started = true;
        self.locks.acquire_mode(self.tx_id, key, mode)
    }

    fn try_lock_mode(&mut self, key: &[u8], mode: LockMode) -> Result<bool> {
        self.started = true;
        self.locks.try_acquire_mode(self.tx_id, key, mode)
    }

    fn refresh_snapshot(&mut self) -> Result<()> {
        BufferedTxn::refresh_snapshot(self)
    }

    fn commit(self: Box<Self>) -> Result<()> {
        self.commit_inner()
    }

    fn rollback(mut self: Box<Self>) {
        self.rollback_inner();
    }
}
