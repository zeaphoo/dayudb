//! 审计日志：只追加事件、SHA-256 哈希链、查询 / 清理 / 校验。
//!
//! 存储布局：
//! - 事件：`/ns/main/db/main/!audit/{ts_micros:016x}/{seq:016x}`
//! - 链头：`/ns/main/db/main/!cat/meta/audit_head`（最后一条事件的哈希）
//! - 清理锚点：`/ns/main/db/main/!cat/meta/audit_anchor`（最后一个被删事件的哈希）

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use dayudb_catalog::{AUDIT_ANCHOR_KEY, AUDIT_HEAD_KEY, AUDIT_PREFIX};
use dayudb_encoding::{decode_revisioned, encode_revisioned};
use dayudb_storage::{Engine, ReadTransaction};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

const AUDIT_TYPE: u8 = 15;
const AUDIT_VERSION: u16 = 1;
const HASH_LEN: usize = 32;
const MAX_STATEMENT_CHARS: usize = 4096;

/// 串行化「读链头 + 写事件」；单进程独占数据目录，进程内互斥即可。
static APPEND_LOCK: Mutex<()> = Mutex::new(());
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// 审计模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuditMode {
    /// 不记录。
    #[default]
    Off,
    /// DDL、权限/角色/管理语句，以及任何失败语句。
    Ddl,
    /// 所有语句。
    All,
}

impl AuditMode {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "ddl" => Some(Self::Ddl),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// 语句动作分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Ddl,
    Dml,
    Query,
    Transaction,
    Admin,
    Other,
}

impl Action {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Ddl => "DDL",
            Action::Dml => "DML",
            Action::Query => "QUERY",
            Action::Transaction => "TX",
            Action::Admin => "ADMIN",
            Action::Other => "OTHER",
        }
    }
}

/// 按首个关键字（必要时结合第二个）分类。
#[must_use]
pub fn classify(sql: &str) -> Action {
    let mut words = sql.split_whitespace().map(|word| word.to_ascii_uppercase());
    let first = words.next().unwrap_or_default();
    let second = words.next().unwrap_or_default();
    match first.as_str() {
        "CREATE" | "DROP" | "ALTER" | "COMMENT" | "TRUNCATE" | "REINDEX" => match second.as_str() {
            "ROLE" | "USER" | "DATABASE" | "TABLESPACE" | "SYSTEM" => Action::Admin,
            _ => Action::Ddl,
        },
        "GRANT" | "REVOKE" => Action::Admin,
        "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "COPY" => Action::Dml,
        "SELECT" | "WITH" | "VALUES" | "EXPLAIN" | "SHOW" => Action::Query,
        "BEGIN" | "START" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" | "RELEASE" | "SET" | "RESET" => {
            Action::Transaction
        }
        "BACKUP" | "ANALYZE" | "VACUUM" | "LISTEN" | "UNLISTEN" | "NOTIFY" | "DECLARE"
        | "FETCH" | "MOVE" | "CLOSE" | "PREPARE" | "EXECUTE" | "DEALLOCATE" => Action::Admin,
        _ => Action::Other,
    }
}

/// 当前模式是否需要记录该语句；失败语句在非 `off` 模式下总是记录。
#[must_use]
pub fn should_audit(mode: AuditMode, action: Action, failed: bool) -> bool {
    match mode {
        AuditMode::Off => false,
        AuditMode::Ddl => failed || matches!(action, Action::Ddl | Action::Admin),
        AuditMode::All => true,
    }
}

/// 一条审计事件。
#[derive(Debug, Clone, Default)]
pub struct AuditEvent {
    pub ts_micros: i64,
    pub user: String,
    pub pid: i64,
    pub database: String,
    pub client: Option<String>,
    pub application: Option<String>,
    pub action: String,
    pub statement: String,
    pub sqlstate: Option<String>,
    pub affected: u64,
    pub duration_us: u64,
    pub csn: u64,
    pub prev_hash: Vec<u8>,
    pub hash: Vec<u8>,
}

impl AuditEvent {
    #[must_use]
    pub fn time(&self) -> String {
        format_time(self.ts_micros)
    }
}

/// 校验结果。
#[derive(Debug, Clone)]
pub struct AuditVerification {
    pub events: u64,
    pub valid: bool,
    pub problem: Option<String>,
}

#[must_use]
pub fn now_micros() -> i64 {
    crate::value::now_micros()
}

/// 解析 RFC3339 时间。
pub fn parse_time(text: &str) -> Result<i64> {
    let parsed =
        time::OffsetDateTime::parse(text.trim(), &time::format_description::well_known::Rfc3339)
            .map_err(|_| Error::sql("22007", format!("invalid timestamp: {text}")))?;
    Ok((parsed.unix_timestamp_nanos() / 1_000) as i64)
}

/// 格式化为 RFC3339（解析失败时退回微秒数字）。
#[must_use]
pub fn format_time(micros: i64) -> String {
    let nanos = i128::from(micros) * 1_000;
    time::OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .ok()
        .and_then(|datetime| {
            datetime
                .format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| micros.to_string())
}

/// 截断超长语句（参数值不记录，语句本身限制长度）。
#[must_use]
pub fn truncate_statement(sql: &str) -> String {
    if sql.chars().count() <= MAX_STATEMENT_CHARS {
        return sql.to_string();
    }
    let mut truncated: String = sql.chars().take(MAX_STATEMENT_CHARS).collect();
    truncated.push('…');
    truncated
}

fn event_key(ts_micros: i64, sequence: u64) -> Vec<u8> {
    format!("{AUDIT_PREFIX}{:016x}/{:016x}", ts_micros as u64, sequence).into_bytes()
}

fn hash_event(event: &AuditEvent) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(&event.prev_hash);
    hasher.update(event.ts_micros.to_be_bytes());
    hasher.update(event.pid.to_be_bytes());
    for text in [
        &event.user,
        &event.database,
        &event.action,
        &event.statement,
    ] {
        hasher.update((text.len() as u32).to_be_bytes());
        hasher.update(text.as_bytes());
    }
    for text in [&event.client, &event.application, &event.sqlstate] {
        match text {
            Some(text) => {
                hasher.update([1]);
                hasher.update((text.len() as u32).to_be_bytes());
                hasher.update(text.as_bytes());
            }
            None => hasher.update([0]),
        }
    }
    hasher.update(event.affected.to_be_bytes());
    hasher.update(event.duration_us.to_be_bytes());
    hasher.update(event.csn.to_be_bytes());
    hasher.finalize().to_vec()
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn push_optional(out: &mut Vec<u8>, text: Option<&str>) {
    match text {
        Some(text) => {
            out.push(1);
            push_text(out, text);
        }
        None => out.push(0),
    }
}

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn failure(&self) -> Error {
        Error::internal("corrupted audit event")
    }

    fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .position
            .checked_add(len)
            .ok_or_else(|| self.failure())?;
        if end > self.data.len() {
            return Err(self.failure());
        }
        let slice = &self.data[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(
            self.bytes(4)?.try_into().expect("length checked"),
        ))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(
            self.bytes(8)?.try_into().expect("length checked"),
        ))
    }

    fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_be_bytes(
            self.bytes(8)?.try_into().expect("length checked"),
        ))
    }

    fn text(&mut self) -> Result<String> {
        let len = self.u32()? as usize;
        let bytes = self.bytes(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| self.failure())
    }

    fn optional_text(&mut self) -> Result<Option<String>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.text()?)),
            _ => Err(self.failure()),
        }
    }
}

fn encode_event(event: &AuditEvent) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&event.ts_micros.to_be_bytes());
    push_text(&mut payload, &event.user);
    payload.extend_from_slice(&event.pid.to_be_bytes());
    push_text(&mut payload, &event.database);
    push_optional(&mut payload, event.client.as_deref());
    push_optional(&mut payload, event.application.as_deref());
    push_text(&mut payload, &event.action);
    push_text(&mut payload, &event.statement);
    push_optional(&mut payload, event.sqlstate.as_deref());
    payload.extend_from_slice(&event.affected.to_be_bytes());
    payload.extend_from_slice(&event.duration_us.to_be_bytes());
    payload.extend_from_slice(&event.csn.to_be_bytes());
    payload.extend_from_slice(&event.prev_hash);
    payload.extend_from_slice(&event.hash);
    encode_revisioned(AUDIT_TYPE, AUDIT_VERSION, &payload)
}

fn decode_event(bytes: &[u8]) -> Result<AuditEvent> {
    let payload = decode_revisioned(bytes, AUDIT_TYPE, AUDIT_VERSION)?;
    let mut reader = Reader::new(payload);
    let ts_micros = reader.i64()?;
    let user = reader.text()?;
    let pid = reader.i64()?;
    let database = reader.text()?;
    let client = reader.optional_text()?;
    let application = reader.optional_text()?;
    let action = reader.text()?;
    let statement = reader.text()?;
    let sqlstate = reader.optional_text()?;
    let affected = reader.u64()?;
    let duration_us = reader.u64()?;
    let csn = reader.u64()?;
    let prev_hash = reader.bytes(HASH_LEN)?.to_vec();
    let hash = reader.bytes(HASH_LEN)?.to_vec();
    Ok(AuditEvent {
        ts_micros,
        user,
        pid,
        database,
        client,
        application,
        action,
        statement,
        sqlstate,
        affected,
        duration_us,
        csn,
        prev_hash,
        hash,
    })
}

/// 追加一条事件；`csn` 为 0 时取当前已提交的最大 CSN。
pub fn append(engine: &dyn Engine, mut event: AuditEvent) -> Result<()> {
    let _guard = APPEND_LOCK.lock().expect("audit lock poisoned");
    let mut tx = engine.begin_write()?;
    if event.csn == 0 {
        event.csn = dayudb_catalog::cached_csn();
    }
    event.database = if event.database.is_empty() {
        "main".to_string()
    } else {
        event.database
    };
    event.prev_hash = tx
        .get(AUDIT_HEAD_KEY)?
        .filter(|hash| hash.len() == HASH_LEN)
        .unwrap_or_else(|| vec![0u8; HASH_LEN]);
    event.hash = hash_event(&event);
    let key = event_key(event.ts_micros, SEQUENCE.fetch_add(1, Ordering::Relaxed));
    tx.set(&key, &encode_event(&event))?;
    tx.set(AUDIT_HEAD_KEY, &event.hash)?;
    tx.commit()?;
    Ok(())
}

/// 列出审计事件（按时间升序）。
pub fn list(
    engine: &dyn Engine,
    since_micros: Option<i64>,
    limit: usize,
) -> Result<Vec<AuditEvent>> {
    let read = engine.begin_read()?;
    list_with(&*read, since_micros, limit)
}

fn list_with(
    read: &dyn ReadTransaction,
    since_micros: Option<i64>,
    limit: usize,
) -> Result<Vec<AuditEvent>> {
    let mut events = Vec::new();
    for pair in read.scan_prefix(AUDIT_PREFIX.as_bytes())? {
        let (_, value) = pair?;
        let event = decode_event(&value)?;
        if since_micros.is_some_and(|since| event.ts_micros < since) {
            continue;
        }
        events.push(event);
        if events.len() >= limit {
            break;
        }
    }
    Ok(events)
}

/// 删除早于 `before_micros` 的事件；返回删除条数，并推进哈希链锚点。
pub fn prune(engine: &dyn Engine, before_micros: i64) -> Result<u64> {
    let _guard = APPEND_LOCK.lock().expect("audit lock poisoned");
    let mut tx = engine.begin_write()?;
    let mut stale: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for pair in tx.scan_prefix(AUDIT_PREFIX.as_bytes())? {
        let (key, value) = pair?;
        let event = decode_event(&value)?;
        if event.ts_micros >= before_micros {
            break;
        }
        stale.push((key, event.hash));
    }
    let removed = stale.len() as u64;
    for (key, _) in &stale {
        tx.delete(key)?;
    }
    if let Some((_, hash)) = stale.last() {
        tx.set(AUDIT_ANCHOR_KEY, hash)?;
    }
    tx.commit()?;
    Ok(removed)
}

/// 按顺序校验哈希链。
pub fn verify(engine: &dyn Engine) -> Result<AuditVerification> {
    let read = engine.begin_read()?;
    let expected_prev = read.get(AUDIT_ANCHOR_KEY)?.unwrap_or_default();
    if !expected_prev.is_empty() && expected_prev.len() != HASH_LEN {
        return Ok(AuditVerification {
            events: 0,
            valid: false,
            problem: Some("invalid audit anchor".into()),
        });
    }
    let mut events = 0u64;
    let mut last_hash = if expected_prev.is_empty() {
        vec![0u8; HASH_LEN]
    } else {
        expected_prev.clone()
    };
    for pair in read.scan_prefix(AUDIT_PREFIX.as_bytes())? {
        let (key, value) = pair?;
        let event = decode_event(&value)?;
        events += 1;
        if event.prev_hash != last_hash {
            return Ok(AuditVerification {
                events,
                valid: false,
                problem: Some(format!(
                    "prev hash mismatch at {}",
                    String::from_utf8_lossy(&key)
                )),
            });
        }
        if hash_event(&event) != event.hash {
            return Ok(AuditVerification {
                events,
                valid: false,
                problem: Some(format!(
                    "hash mismatch at {}",
                    String::from_utf8_lossy(&key)
                )),
            });
        }
        last_hash = event.hash;
    }
    let head = read.get(AUDIT_HEAD_KEY)?.unwrap_or_default();
    if !head.is_empty() && head != last_hash {
        return Ok(AuditVerification {
            events,
            valid: false,
            problem: Some("audit head does not match the last event".into()),
        });
    }
    Ok(AuditVerification {
        events,
        valid: true,
        problem: None,
    })
}
