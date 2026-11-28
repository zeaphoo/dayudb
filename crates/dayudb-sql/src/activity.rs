//! 会话活动登记表：`pg_stat_activity` 的数据来源。
//!
//! 只保存在进程内（重启后清空），与 PostgreSQL 的统计视图语义一致：
//! 它反映「当前实例的连接状态」，不是持久化数据。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub const STATE_ACTIVE: &str = "active";
pub const STATE_IDLE: &str = "idle";

#[derive(Debug, Clone)]
pub struct Activity {
    pub pid: i64,
    pub user: String,
    pub state: &'static str,
    pub query: String,
    pub backend_start: i64,
}

static NEXT_PID: AtomicU64 = AtomicU64::new(1);
static REGISTRY: OnceLock<Mutex<BTreeMap<i64, Activity>>> = OnceLock::new();

fn registry() -> &'static Mutex<BTreeMap<i64, Activity>> {
    REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn now_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_micros() as i64)
}

/// 登记一个新会话，返回它的 pid。
pub fn register(user: &str) -> i64 {
    let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed) as i64;
    registry()
        .lock()
        .expect("activity registry poisoned")
        .insert(
            pid,
            Activity {
                pid,
                user: user.to_string(),
                state: STATE_IDLE,
                query: String::new(),
                backend_start: now_micros(),
            },
        );
    pid
}

pub fn unregister(pid: i64) {
    registry()
        .lock()
        .expect("activity registry poisoned")
        .remove(&pid);
}

pub fn set_user(pid: i64, user: &str) {
    if let Some(activity) = registry()
        .lock()
        .expect("activity registry poisoned")
        .get_mut(&pid)
    {
        activity.user = user.to_string();
    }
}

pub fn set_query(pid: i64, state: &'static str, query: &str) {
    if let Some(activity) = registry()
        .lock()
        .expect("activity registry poisoned")
        .get_mut(&pid)
    {
        activity.state = state;
        activity.query = if state == STATE_ACTIVE {
            query.to_string()
        } else {
            String::new()
        };
    }
}

#[must_use]
pub fn snapshot() -> Vec<Activity> {
    registry()
        .lock()
        .expect("activity registry poisoned")
        .values()
        .cloned()
        .collect()
}
