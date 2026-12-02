//! dayudb 的 pgwire v3 协议核心（M4 基础版）。

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use dayudb::{
    parse_array_literal, parse_bytea, parse_copy, parse_date, parse_interval, parse_numeric,
    parse_time, parse_timestamp, ArrayKind, ColumnInfo, ColumnType, CopyFormat, CopyOptions,
    CopyStatement, Database, Json, QueryResult, Session, Value,
};

const MAX_MESSAGE: usize = 16 * 1024 * 1024;

static BACKEND_SECRET: AtomicU32 = AtomicU32::new(1);
static CANCEL_TARGETS: OnceLock<Mutex<HashMap<(i32, u32), TcpStream>>> = OnceLock::new();

fn cancel_targets() -> &'static Mutex<HashMap<(i32, u32), TcpStream>> {
    CANCEL_TARGETS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone)]
struct PreparedStatement {
    sql: String,
    param_oids: Vec<u32>,
}

#[derive(Debug)]
struct Portal {
    statement: String,
    params: Vec<Value>,
    result_formats: Vec<i16>,
    execution: Option<PortalExecution>,
    /// 简单查询的 keyset 分批状态；与 `execution` 互斥。
    stream: Option<StreamState>,
}

#[derive(Debug)]
struct StreamState {
    sql: String,
    params: Vec<Value>,
    last_key: Option<Vec<u8>>,
    done: bool,
    sent: u64,
}

#[derive(Debug)]
struct PortalExecution {
    result: QueryResult,
    tag: String,
    position: usize,
}

#[derive(Debug)]
struct ProtocolError {
    sqlstate: String,
    message: String,
}

impl ProtocolError {
    fn new(sqlstate: &str, message: impl Into<String>) -> Self {
        Self {
            sqlstate: sqlstate.to_string(),
            message: message.into(),
        }
    }

    fn from_sql(error: dayudb::Error) -> Self {
        Self {
            sqlstate: error.sqlstate().to_string(),
            message: error.to_string(),
        }
    }
}

struct TlsWriter {
    connection: Arc<Mutex<rustls::ServerConnection>>,
    stream: TcpStream,
}

impl TlsWriter {
    fn message(&mut self, kind: u8, payload: &[u8]) -> io::Result<()> {
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| io::Error::other("TLS state poisoned"))?;
        write_message(&mut connection.writer(), kind, payload)?;
        while connection.wants_write() {
            connection.write_tls(&mut self.stream)?;
        }
        self.stream.flush()
    }
}

#[derive(Clone)]
pub(crate) enum WireWriter {
    Plain(Arc<Mutex<TcpStream>>),
    Tls(Arc<Mutex<TlsWriter>>),
}

impl WireWriter {
    fn new_plain(stream: TcpStream) -> Self {
        WireWriter::Plain(Arc::new(Mutex::new(stream)))
    }

    fn message(&self, kind: u8, payload: &[u8]) -> io::Result<()> {
        if std::env::var_os("DAYUDB_LOG_PROTOCOL").is_some() {
            eprintln!("SEND: {} ({})", kind as char, payload.len());
        }
        match self {
            WireWriter::Plain(stream) => {
                let mut stream = stream
                    .lock()
                    .map_err(|_| io::Error::other("connection writer poisoned"))?;
                write_message(&mut *stream, kind, payload)
            }
            WireWriter::Tls(stream) => {
                let mut stream = stream
                    .lock()
                    .map_err(|_| io::Error::other("connection writer poisoned"))?;
                stream.message(kind, payload)
            }
        }
    }
}

struct ChannelReader {
    receiver: Receiver<Vec<u8>>,
    buffer: Vec<u8>,
    position: usize,
}

impl Read for ChannelReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.position == self.buffer.len() {
            self.buffer = self.receiver.recv().map_err(|_| {
                io::Error::new(io::ErrorKind::UnexpectedEof, "TLS connection closed")
            })?;
            self.position = 0;
        }
        let count = output.len().min(self.buffer.len() - self.position);
        output[..count].copy_from_slice(&self.buffer[self.position..self.position + count]);
        self.position += count;
        Ok(count)
    }
}

fn spawn_tls_reader(
    connection: Arc<Mutex<rustls::ServerConnection>>,
    mut stream: TcpStream,
) -> io::Result<ChannelReader> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut raw = [0u8; 16 * 1024];
        loop {
            let count = match stream.read(&mut raw) {
                Ok(0) | Err(_) => break,
                Ok(count) => count,
            };
            let mut connection = match connection.lock() {
                Ok(connection) => connection,
                Err(_) => break,
            };
            if connection.read_tls(&mut &raw[..count]).is_err()
                || connection.process_new_packets().is_err()
            {
                break;
            }
            let mut plain = Vec::new();
            let mut buffer = [0u8; 8192];
            loop {
                match connection.reader().read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => plain.extend_from_slice(&buffer[..count]),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            if !plain.is_empty() && sender.send(plain).is_err() {
                break;
            }
        }
    });
    Ok(ChannelReader {
        receiver,
        buffer: Vec::new(),
        position: 0,
    })
}

#[derive(Default)]
pub struct NotifyHub {
    listeners: Mutex<HashMap<String, Vec<(u32, WireWriter)>>>,
}

impl NotifyHub {
    fn listen(&self, channel: &str, connection: u32, writer: &WireWriter) {
        let mut listeners = self.listeners.lock().expect("notification hub poisoned");
        let entries = listeners.entry(channel.to_string()).or_default();
        if !entries.iter().any(|(id, _)| *id == connection) {
            entries.push((connection, writer.clone()));
        }
    }

    fn unlisten(&self, channel: Option<&str>, connection: u32) {
        let mut listeners = self.listeners.lock().expect("notification hub poisoned");
        if let Some(channel) = channel {
            if let Some(entries) = listeners.get_mut(channel) {
                entries.retain(|(id, _)| *id != connection);
                if entries.is_empty() {
                    listeners.remove(channel);
                }
            }
        } else {
            for entries in listeners.values_mut() {
                entries.retain(|(id, _)| *id != connection);
            }
            listeners.retain(|_, entries| !entries.is_empty());
        }
    }

    fn remove_connection(&self, connection: u32) {
        self.unlisten(None, connection);
    }

    fn notify(&self, channel: &str, payload: &str, pid: i32) {
        let targets = self
            .listeners
            .lock()
            .expect("notification hub poisoned")
            .get(channel)
            .cloned()
            .unwrap_or_default();
        let mut response = Vec::new();
        response.extend_from_slice(&pid.to_be_bytes());
        response.extend_from_slice(channel.as_bytes());
        response.push(0);
        response.extend_from_slice(payload.as_bytes());
        response.push(0);
        for (_, writer) in targets {
            let _ = writer.message(b'A', &response);
        }
    }
}

static NEXT_CONNECTION: AtomicU32 = AtomicU32::new(1);

struct ConnectionGuard {
    hub: Arc<NotifyHub>,
    connection: u32,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.hub.remove_connection(self.connection);
    }
}

pub(crate) enum ConnectionReader {
    Plain(TcpStream),
    Tls(ChannelReader),
}

impl ConnectionReader {
    fn read_typed(&mut self) -> io::Result<Option<(u8, Vec<u8>)>> {
        match self {
            ConnectionReader::Plain(stream) => read_typed(stream),
            ConnectionReader::Tls(stream) => read_typed(stream),
        }
    }
}

pub fn serve_connection(stream: TcpStream, database: Arc<Database>) -> io::Result<()> {
    serve_connection_with_hub(stream, database, Arc::new(NotifyHub::default()))
}

pub fn serve_connection_with_hub(
    stream: TcpStream,
    database: Arc<Database>,
    hub: Arc<NotifyHub>,
) -> io::Result<()> {
    let reader = ConnectionReader::Plain(stream.try_clone()?);
    let writer = WireWriter::new_plain(stream);
    serve_connection_io(reader, writer, database, hub, None, None)
}

fn serve_connection_io(
    mut reader: ConnectionReader,
    writer: WireWriter,
    database: Arc<Database>,
    hub: Arc<NotifyHub>,
    user: Option<String>,
    client: Option<String>,
) -> io::Result<()> {
    let connection = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed);
    let _guard = ConnectionGuard {
        hub: Arc::clone(&hub),
        connection,
    };
    let mut session = match user {
        Some(user) => database.connect_as(user),
        None => database.connect(),
    };
    session.set_client(client);
    let mut statements: HashMap<String, PreparedStatement> = HashMap::new();
    let mut portals: HashMap<String, Portal> = HashMap::new();
    let mut extended_error = false;
    // 连接当前在 hub 里注册的频道（与 Session 的已提交订阅对比后同步）。
    let mut subscriptions: std::collections::HashSet<String> = std::collections::HashSet::new();

    loop {
        let Some((kind, payload)) = reader.read_typed()? else {
            return Ok(());
        };
        if std::env::var_os("DAYUDB_LOG_PROTOCOL").is_some() {
            eprintln!("PROTO: {} ({})", kind as char, payload.len());
        }

        // PostgreSQL 在扩展查询周期内出错后，会忽略除 Sync 之外的消息。
        if extended_error {
            match kind {
                b'S' => {
                    session.rollback_implicit();
                    if !session.in_transaction() {
                        portals.clear();
                    }
                    extended_error = false;
                    write_ready(&writer, session.transaction_status())?;
                }
                b'X' => return Ok(()),
                _ => {}
            }
            continue;
        }

        // 扩展查询周期在第一个解析/执行动作上建立隐式事务；已有事务时为空操作。
        if matches!(kind, b'P' | b'E') {
            if let Err(error) = session.begin_implicit() {
                fail_sql(&writer, &mut extended_error, error, None)?;
                continue;
            }
        }

        match kind {
            b'Q' => {
                let sql = cstring(&payload, 0);
                if std::env::var_os("DAYUDB_LOG_SQL").is_some() {
                    eprintln!("SQL: {sql}");
                }
                let batch = split_sql(&sql);
                if batch.is_empty() {
                    writer.message(b'I', &[])?;
                } else {
                    if let Err(error) = session.begin_implicit() {
                        write_error(&writer, &ErrorInfo::from_sql(&error), Some(&sql))?;
                        write_ready(&writer, session.transaction_status())?;
                        continue;
                    }
                    let mut failed = false;
                    for statement in batch {
                        // 串内 COMMIT/ROLLBACK 之后，后续语句重新进入隐式事务。
                        if !session.in_transaction() {
                            if let Err(error) = session.begin_implicit() {
                                write_error(
                                    &writer,
                                    &ErrorInfo::from_sql(&error),
                                    Some(&statement),
                                )?;
                                failed = true;
                                break;
                            }
                        }
                        if let Some(copy) = parse_protocol_copy(&statement) {
                            match handle_copy(&mut reader, &writer, &mut session, &copy) {
                                Ok(()) => {}
                                Err(CopyError::Protocol(error)) => {
                                    write_error(
                                        &writer,
                                        &ErrorInfo::from_protocol(&error),
                                        Some(&statement),
                                    )?;
                                    failed = true;
                                }
                                Err(CopyError::Io(error)) => return Err(error),
                            }
                            break;
                        }
                        match session.execute(&statement, &[]) {
                            Ok(result) => write_result(&writer, &statement, &result, &[], true)?,
                            Err(error) => {
                                write_error(
                                    &writer,
                                    &ErrorInfo::from_sql(&error),
                                    Some(&statement),
                                )?;
                                failed = true;
                                break;
                            }
                        }
                    }
                    if failed {
                        session.rollback_implicit();
                    } else if let Err(error) = session.commit_implicit() {
                        write_error(&writer, &ErrorInfo::from_sql(&error), Some(&sql))?;
                    }
                    // 事务结束（COMMIT/ROLLBACK 或隐式提交）时销毁 portal。
                    if !session.in_transaction() {
                        portals.clear();
                    }
                    flush_notifications(
                        &hub,
                        &writer,
                        connection,
                        &mut session,
                        &mut subscriptions,
                    )?;
                }
                write_ready(&writer, session.transaction_status())?;
            }
            b'P' => match parse_parse_message(&payload) {
                Ok((name, sql, mut param_oids)) => {
                    if std::env::var_os("DAYUDB_LOG_SQL").is_some() {
                        eprintln!("PARSE: {sql}");
                    }
                    if param_oids.contains(&0) {
                        resolve_parameter_oids(&mut session, &sql, &mut param_oids);
                    }
                    if !name.is_empty() && statements.contains_key(&name) {
                        let error = ProtocolError::new(
                            "42P05",
                            format!("prepared statement \"{name}\" already exists"),
                        );
                        fail(&writer, &mut extended_error, &error)?;
                    } else {
                        statements.insert(name, PreparedStatement { sql, param_oids });
                        writer.message(b'1', &[])?;
                    }
                }
                Err(error) => fail(&writer, &mut extended_error, &error)?,
            },
            b'B' => match parse_bind_message(&payload, &statements) {
                Ok((name, portal)) => {
                    if !name.is_empty() && portals.contains_key(&name) {
                        let error = ProtocolError::new(
                            "42P03",
                            format!("portal \"{name}\" already exists"),
                        );
                        fail(&writer, &mut extended_error, &error)?;
                    } else {
                        portals.insert(name, portal);
                        writer.message(b'2', &[])?;
                    }
                }
                Err(error) => fail(&writer, &mut extended_error, &error)?,
            },
            b'D' => match describe_message(&payload) {
                Ok((target, name)) => {
                    if target == b'S' {
                        let Some(statement) = statements.get(&name) else {
                            let error =
                                ProtocolError::new("26000", "prepared statement does not exist");
                            fail(&writer, &mut extended_error, &error)?;
                            continue;
                        };
                        write_parameter_description(&writer, &statement.param_oids)?;
                        let params: Vec<Value> = statement
                            .param_oids
                            .iter()
                            .map(|oid| describe_value(*oid))
                            .collect();
                        match session.describe(&statement.sql, &params) {
                            Ok(Some(columns)) => {
                                write_row_description(&writer, &columns, &[])?;
                            }
                            Ok(None) => writer.message(b'n', &[])?,
                            Err(error) => {
                                fail_sql(&writer, &mut extended_error, error, Some(&statement.sql))?
                            }
                        }
                    } else if target == b'P' {
                        let Some(portal) = portals.get_mut(&name) else {
                            let error = ProtocolError::new("26000", "portal does not exist");
                            fail(&writer, &mut extended_error, &error)?;
                            continue;
                        };
                        let Some(statement) = statements.get(&portal.statement) else {
                            let error =
                                ProtocolError::new("26000", "prepared statement does not exist");
                            fail(&writer, &mut extended_error, &error)?;
                            continue;
                        };
                        match session.describe(&statement.sql, &portal.params) {
                            Ok(Some(columns)) => {
                                if let Err(error) =
                                    validate_result_formats(&portal.result_formats, columns.len())
                                {
                                    fail(&writer, &mut extended_error, &error)?;
                                } else {
                                    write_row_description(
                                        &writer,
                                        &columns,
                                        &portal.result_formats,
                                    )?;
                                }
                            }
                            Ok(None) => {
                                writer.message(b'n', &[])?;
                            }
                            Err(error) => {
                                fail_sql(&writer, &mut extended_error, error, Some(&statement.sql))?
                            }
                        }
                    } else {
                        let error = ProtocolError::new("08P01", "invalid Describe target");
                        fail(&writer, &mut extended_error, &error)?;
                    }
                }
                Err(error) => fail(&writer, &mut extended_error, &error)?,
            },
            b'E' => match execute_message(&payload) {
                Ok((name, max_rows)) if max_rows >= 0 => {
                    let Some(portal) = portals.get_mut(&name) else {
                        let error = ProtocolError::new("26000", "portal does not exist");
                        fail(&writer, &mut extended_error, &error)?;
                        continue;
                    };
                    let Some(statement) = statements.get(&portal.statement) else {
                        let error =
                            ProtocolError::new("26000", "prepared statement does not exist");
                        fail(&writer, &mut extended_error, &error)?;
                        continue;
                    };
                    execute_portal(
                        &writer,
                        &mut session,
                        statement,
                        portal,
                        max_rows as usize,
                        &mut extended_error,
                    )?;
                }
                Ok((_, _)) => {
                    let error = ProtocolError::new("08P01", "negative max_rows");
                    fail(&writer, &mut extended_error, &error)?;
                }
                Err(error) => fail(&writer, &mut extended_error, &error)?,
            },
            b'S' => {
                if let Err(error) = session.commit_implicit() {
                    write_error(&writer, &ErrorInfo::from_sql(&error), None)?;
                }
                // 隐式事务在 Sync 结束；portal 随之销毁（显式事务内保留）。
                if !session.in_transaction() {
                    portals.clear();
                }
                flush_notifications(&hub, &writer, connection, &mut session, &mut subscriptions)?;
                write_ready(&writer, session.transaction_status())?;
            }
            b'C' => match close_message(&payload) {
                Ok((target, name)) => {
                    match target {
                        b'S' => {
                            statements.remove(&name);
                        }
                        b'P' => {
                            portals.remove(&name);
                        }
                        _ => {
                            let error = ProtocolError::new("08P01", "invalid Close target");
                            fail(&writer, &mut extended_error, &error)?;
                            continue;
                        }
                    }
                    writer.message(b'3', &[])?;
                }
                Err(error) => fail(&writer, &mut extended_error, &error)?,
            },
            b'H' => {}
            b'X' => return Ok(()),
            _ => {
                let error = ProtocolError::new("08P01", "unsupported protocol message");
                fail(&writer, &mut extended_error, &error)?;
            }
        }
    }
}

fn fail(writer: &WireWriter, extended_error: &mut bool, error: &ProtocolError) -> io::Result<()> {
    write_error(writer, &ErrorInfo::from_protocol(error), None)?;
    *extended_error = true;
    Ok(())
}

fn fail_sql(
    writer: &WireWriter,
    extended_error: &mut bool,
    error: dayudb::Error,
    sql: Option<&str>,
) -> io::Result<()> {
    write_error(writer, &ErrorInfo::from_sql(&error), sql)?;
    *extended_error = true;
    Ok(())
}

fn execute_portal(
    writer: &WireWriter,
    session: &mut Session,
    statement: &PreparedStatement,
    portal: &mut Portal,
    max_rows: usize,
    extended_error: &mut bool,
) -> io::Result<()> {
    // 简单查询（无排序/聚合/LIMIT）走 keyset 分批，避免整结果集物化。
    if portal.execution.is_none() && portal.stream.is_none() && max_rows > 0 {
        match session.stream_select(&statement.sql, &portal.params, None, 0) {
            Ok(Some(_)) => {
                portal.stream = Some(StreamState {
                    sql: statement.sql.clone(),
                    params: portal.params.clone(),
                    last_key: None,
                    done: false,
                    sent: 0,
                });
                stream_portal_step(writer, session, portal, max_rows, extended_error)?;
                return Ok(());
            }
            Ok(None) => {}
            Err(error) => return fail_sql(writer, extended_error, error, Some(&statement.sql)),
        }
    }
    if portal.stream.is_some() {
        stream_portal_step(writer, session, portal, max_rows, extended_error)?;
        return Ok(());
    }

    if portal.execution.is_none() {
        match session.execute(&statement.sql, &portal.params) {
            Ok(result) => {
                let tag = command_tag(&statement.sql, &result);
                portal.execution = Some(PortalExecution {
                    result,
                    tag,
                    position: 0,
                });
            }
            Err(error) => return fail_sql(writer, extended_error, error, Some(&statement.sql)),
        }
    }

    let execution = portal.execution.as_mut().expect("execution was set");
    let columns = &execution.result.columns;
    if let Err(error) = validate_result_formats(&portal.result_formats, columns.len()) {
        return fail(writer, extended_error, &error);
    }

    let total = execution.result.rows.len();
    let end = if max_rows == 0 {
        total
    } else {
        execution.position.saturating_add(max_rows).min(total)
    };
    for row in &execution.result.rows[execution.position..end] {
        write_data_row(writer, row, columns, &portal.result_formats)?;
    }
    execution.position = end;

    if end < total {
        writer.message(b's', &[])?;
    } else {
        write_command_complete(writer, &execution.tag)?;
    }
    Ok(())
}

/// 读取一批流式结果并写出；返回 `false` 表示该语句不支持流式（调用方回退）。
fn stream_portal_step(
    writer: &WireWriter,
    session: &mut Session,
    portal: &mut Portal,
    max_rows: usize,
    extended_error: &mut bool,
) -> io::Result<()> {
    let Some(mut state) = portal.stream.take() else {
        return Ok(());
    };
    if state.done {
        write_command_complete(writer, &format!("SELECT {}", state.sent))?;
        portal.stream = Some(state);
        return Ok(());
    }
    let batch = match session.stream_select(
        &state.sql,
        &state.params,
        state.last_key.as_deref(),
        max_rows,
    ) {
        Ok(Some(batch)) => batch,
        Ok(None) => {
            portal.stream = Some(state);
            return Ok(());
        }
        Err(error) => {
            let sql = state.sql.clone();
            portal.stream = Some(state);
            return fail_sql(writer, extended_error, error, Some(&sql));
        }
    };
    if let Err(error) = validate_result_formats(&portal.result_formats, batch.columns.len()) {
        portal.stream = Some(state);
        return fail(writer, extended_error, &error);
    }
    for row in &batch.rows {
        write_data_row(writer, row, &batch.columns, &portal.result_formats)?;
    }
    state.sent += batch.rows.len() as u64;
    if batch.last_key.is_some() {
        state.last_key = batch.last_key;
    }
    state.done = batch.done;
    let done = state.done;
    let sent = state.sent;
    portal.stream = Some(state);
    if done {
        write_command_complete(writer, &format!("SELECT {sent}"))?;
    } else {
        writer.message(b's', &[])?;
    }
    Ok(())
}

fn parse_parse_message(payload: &[u8]) -> Result<(String, String, Vec<u32>), ProtocolError> {
    let mut reader = MessageReader::new(payload);
    let name = reader.cstring()?;
    let sql = reader.cstring()?;
    let count = reader.u16()? as usize;
    let mut param_oids = Vec::with_capacity(count);
    for _ in 0..count {
        param_oids.push(reader.u32()?);
    }
    reader.finish()?;

    // 客户端未指定的参数（OID 0）留给 Parse 阶段推断；数量不足时补 0。
    if param_oids.is_empty() {
        param_oids = vec![0; max_parameter(&sql)];
    } else {
        let max = max_parameter(&sql);
        if max > param_oids.len() {
            param_oids.resize(max, 0);
        }
    }
    Ok((name, sql, param_oids))
}

fn resolve_parameter_oids(session: &mut Session, sql: &str, param_oids: &mut [u32]) {
    let inferred = session.infer_parameter_types(sql, param_oids.len());
    if std::env::var_os("DAYUDB_DEBUG_INFER").is_some() {
        if let Err(error) = &inferred {
            eprintln!("parameter inference failed: {error}");
        }
    }
    if let Ok(types) = inferred {
        for (oid, ty) in param_oids.iter_mut().zip(types) {
            if *oid == 0 {
                *oid = type_oid(ty);
            }
        }
    }
    for oid in param_oids.iter_mut() {
        if *oid == 0 {
            *oid = 25;
        }
    }
}

fn parse_bind_message(
    payload: &[u8],
    statements: &HashMap<String, PreparedStatement>,
) -> Result<(String, Portal), ProtocolError> {
    let mut reader = MessageReader::new(payload);
    let portal_name = reader.cstring()?;
    let statement_name = reader.cstring()?;
    let Some(statement) = statements.get(&statement_name) else {
        return Err(ProtocolError::new(
            "26000",
            format!("prepared statement \"{statement_name}\" does not exist"),
        ));
    };

    let format_count = reader.u16()? as usize;
    let mut param_formats = Vec::with_capacity(format_count);
    for _ in 0..format_count {
        let format = reader.i16()?;
        if !matches!(format, 0 | 1) {
            return Err(ProtocolError::new(
                "08P01",
                format!("unsupported parameter format code {format}"),
            ));
        }
        param_formats.push(format);
    }
    if format_count > 1 && format_count != statement.param_oids.len() {
        return Err(ProtocolError::new(
            "08P01",
            "parameter format code count does not match parameter count",
        ));
    }

    let param_count = reader.u16()? as usize;
    if param_count != statement.param_oids.len() {
        return Err(ProtocolError::new(
            "08P01",
            format!(
                "bind message supplies {param_count} parameters, but prepared statement requires {}",
                statement.param_oids.len()
            ),
        ));
    }

    let mut params = Vec::with_capacity(param_count);
    for index in 0..param_count {
        let length = reader.i32()?;
        if length < 0 {
            params.push(Value::Null);
            continue;
        }
        let bytes = reader.bytes(length as usize)?;
        let format = format_code(&param_formats, index);
        let oid = statement.param_oids.get(index).copied().unwrap_or(0);
        let value = if format == 0 {
            parse_text_parameter(bytes, oid)?
        } else {
            parse_binary_parameter(bytes, oid)?
        };
        params.push(value);
    }

    let result_format_count = reader.u16()? as usize;
    let mut result_formats = Vec::with_capacity(result_format_count);
    for _ in 0..result_format_count {
        let format = reader.i16()?;
        if !matches!(format, 0 | 1) {
            return Err(ProtocolError::new(
                "08P01",
                format!("unsupported result format code {format}"),
            ));
        }
        result_formats.push(format);
    }
    reader.finish()?;

    Ok((
        portal_name,
        Portal {
            statement: statement_name,
            params,
            result_formats,
            execution: None,
            stream: None,
        },
    ))
}

fn describe_message(payload: &[u8]) -> Result<(u8, String), ProtocolError> {
    let mut reader = MessageReader::new(payload);
    let target = reader.u8()?;
    let name = reader.cstring()?;
    reader.finish()?;
    Ok((target, name))
}

fn execute_message(payload: &[u8]) -> Result<(String, i32), ProtocolError> {
    let mut reader = MessageReader::new(payload);
    let name = reader.cstring()?;
    let max_rows = reader.i32()?;
    reader.finish()?;
    Ok((name, max_rows))
}

fn close_message(payload: &[u8]) -> Result<(u8, String), ProtocolError> {
    let mut reader = MessageReader::new(payload);
    let target = reader.u8()?;
    let name = reader.cstring()?;
    reader.finish()?;
    Ok((target, name))
}

fn format_code(formats: &[i16], index: usize) -> i16 {
    if formats.is_empty() {
        0
    } else if formats.len() == 1 {
        formats[0]
    } else {
        formats.get(index).copied().unwrap_or(0)
    }
}

fn validate_result_formats(formats: &[i16], columns: usize) -> Result<(), ProtocolError> {
    if formats.len() > 1 && formats.len() != columns {
        return Err(ProtocolError::new(
            "08P01",
            "result format code count does not match result column count",
        ));
    }
    Ok(())
}

fn describe_value(oid: u32) -> Value {
    match oid {
        20 | 21 | 23 => Value::BigInt(0),
        700 | 701 => Value::Double(0.0),
        16 => Value::Boolean(false),
        17 => Value::Bytea(Vec::new()),
        1082 => Value::Date(0),
        1083 => Value::Time(0),
        1114 => Value::Timestamp(0),
        1184 => Value::TimestampTz(0),
        1186 => Value::Interval {
            months: 0,
            days: 0,
            micros: 0,
        },
        1700 => parse_numeric("0").map_or_else(|_| Value::Text("0".into()), Value::Numeric),
        _ => Value::Text(String::new()),
    }
}

fn parse_text_parameter(bytes: &[u8], oid: u32) -> Result<Value, ProtocolError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| ProtocolError::new("22021", "invalid byte sequence for encoding \"UTF8\""))?;
    let invalid = |ty: &str| {
        ProtocolError::new(
            "22P02",
            format!("invalid input syntax for type {ty}: {text}"),
        )
    };
    match oid {
        0 => Ok(parse_param_heuristic(text)),
        16 => match text.trim().to_ascii_lowercase().as_str() {
            "t" | "true" | "1" | "yes" | "on" => Ok(Value::Boolean(true)),
            "f" | "false" | "0" | "no" | "off" => Ok(Value::Boolean(false)),
            _ => Err(invalid("boolean")),
        },
        17 => parse_bytea(text)
            .map(Value::Bytea)
            .map_err(ProtocolError::from_sql),
        18 | 19 | 25 | 1043 => Ok(Value::Text(text.to_string())),
        20 | 21 | 23 => text
            .trim()
            .parse::<i64>()
            .map(Value::BigInt)
            .map_err(|_| invalid("bigint")),
        700 | 701 => text
            .trim()
            .parse::<f64>()
            .map(Value::Double)
            .map_err(|_| invalid("double precision")),
        1082 => parse_date(text)
            .map(Value::Date)
            .map_err(ProtocolError::from_sql),
        1083 => parse_time(text)
            .map(Value::Time)
            .map_err(ProtocolError::from_sql),
        1114 => parse_timestamp(text)
            .map(Value::Timestamp)
            .map_err(ProtocolError::from_sql),
        1184 => parse_timestamp(text)
            .map(Value::TimestampTz)
            .map_err(ProtocolError::from_sql),
        1186 => parse_interval(text).map_err(ProtocolError::from_sql),
        1700 => parse_numeric(text)
            .map(Value::Numeric)
            .map_err(ProtocolError::from_sql),
        _ => Ok(parse_param_heuristic(text)),
    }
}

fn parse_param_heuristic(text: &str) -> Value {
    if let Ok(value) = text.parse::<i64>() {
        return Value::BigInt(value);
    }
    if let Ok(value) = text.parse::<f64>() {
        return Value::Double(value);
    }
    Value::Text(text.to_string())
}

fn parse_binary_parameter(bytes: &[u8], oid: u32) -> Result<Value, ProtocolError> {
    let invalid =
        || ProtocolError::new("22P02", format!("invalid binary input for type oid {oid}"));
    match oid {
        1000 => decode_array_binary(bytes, ArrayKind::Boolean, oid),
        1007 => decode_array_binary(bytes, ArrayKind::Int, oid),
        1009 => decode_array_binary(bytes, ArrayKind::Text, oid),
        1016 => decode_array_binary(bytes, ArrayKind::BigInt, oid),
        1022 => decode_array_binary(bytes, ArrayKind::Double, oid),
        16 if bytes.len() == 1 => Ok(Value::Boolean(bytes[0] != 0)),
        17 => Ok(Value::Bytea(bytes.to_vec())),
        20 if bytes.len() == 8 => Ok(Value::BigInt(i64::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))),
        21 if bytes.len() == 2 => Ok(Value::BigInt(i16::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ) as i64)),
        23 | 26 | 24 | 2205 | 2206 | 4089 | 4096 if bytes.len() == 4 => Ok(Value::BigInt(
            i32::from_be_bytes(bytes.try_into().expect("length checked")) as i64,
        )),
        18 | 19 | 25 | 1042 | 1043 => std::str::from_utf8(bytes)
            .map(|text| Value::Text(text.to_string()))
            .map_err(|_| ProtocolError::new("22021", "invalid UTF-8 parameter")),
        700 if bytes.len() == 4 => Ok(Value::Double(f32::from_bits(u32::from_be_bytes(
            bytes.try_into().expect("length checked"),
        )) as f64)),
        701 if bytes.len() == 8 => Ok(Value::Double(f64::from_bits(u64::from_be_bytes(
            bytes.try_into().expect("length checked"),
        )))),
        1082 if bytes.len() == 4 => Ok(Value::Date(i32::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))),
        1083 if bytes.len() == 8 => Ok(Value::Time(i64::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))),
        1114 if bytes.len() == 8 => Ok(Value::Timestamp(i64::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))),
        1184 if bytes.len() == 8 => Ok(Value::TimestampTz(i64::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))),
        1186 if bytes.len() == 16 => {
            let micros = i64::from_be_bytes(bytes[0..8].try_into().expect("length checked"));
            let days = i32::from_be_bytes(bytes[8..12].try_into().expect("length checked"));
            let months = i32::from_be_bytes(bytes[12..16].try_into().expect("length checked"));
            Ok(Value::Interval {
                months,
                days,
                micros,
            })
        }
        1700 => {
            let text = decode_numeric_binary(bytes)?;
            parse_numeric(&text)
                .map(Value::Numeric)
                .map_err(ProtocolError::from_sql)
        }
        114 | 3802 => {
            // PostgreSQL 二进制 json/jsonb 带 1 字节版本号；也接受裸文本。
            let text = if bytes.first() == Some(&1) {
                &bytes[1..]
            } else {
                bytes
            };
            std::str::from_utf8(text)
                .map_err(|_| ProtocolError::new("22021", "invalid UTF-8 parameter"))
                .and_then(|text| {
                    Json::parse(text)
                        .map(Value::Jsonb)
                        .map_err(ProtocolError::from_sql)
                })
        }
        2950 if bytes.len() == 16 => {
            let mut text = String::with_capacity(36);
            for (index, byte) in bytes.iter().enumerate() {
                if matches!(index, 4 | 6 | 8 | 10) {
                    text.push('-');
                }
                text.push_str(&format!("{byte:02x}"));
            }
            dayudb::parse_uuid(&text)
                .map(Value::Uuid)
                .map_err(ProtocolError::from_sql)
        }
        _ => Err(invalid()),
    }
}

fn decode_numeric_binary(bytes: &[u8]) -> Result<String, ProtocolError> {
    if bytes.len() < 8 {
        return Err(ProtocolError::new("22P02", "numeric binary is too short"));
    }
    let ndigits = i16::from_be_bytes(bytes[0..2].try_into().expect("length checked"));
    let weight = i16::from_be_bytes(bytes[2..4].try_into().expect("length checked"));
    let sign = u16::from_be_bytes(bytes[4..6].try_into().expect("length checked"));
    let dscale = u16::from_be_bytes(bytes[6..8].try_into().expect("length checked")) as usize;
    if ndigits < 0 || bytes.len() != 8 + ndigits as usize * 2 {
        return Err(ProtocolError::new("22P02", "invalid numeric binary length"));
    }
    if sign == 0xC000 {
        return Err(ProtocolError::new("0A000", "numeric NaN is not supported"));
    }
    let digits: Vec<i16> = bytes[8..]
        .chunks_exact(2)
        .map(|chunk| i16::from_be_bytes(chunk.try_into().expect("length checked")))
        .collect();

    let mut integer = String::new();
    if weight >= 0 {
        for position in 0..=weight as usize {
            let digit = digits.get(position).copied().unwrap_or(0);
            if position == 0 {
                integer.push_str(&digit.to_string());
            } else {
                integer.push_str(&format!("{digit:04}"));
            }
        }
    } else {
        integer.push('0');
    }

    let mut fraction = String::new();
    if dscale > 0 {
        let groups = dscale.div_ceil(4);
        for group in 0..groups {
            let digit_index = i32::from(weight) + 1 + group as i32;
            let digit = if digit_index >= 0 {
                digits.get(digit_index as usize).copied().unwrap_or(0)
            } else {
                0
            };
            fraction.push_str(&format!("{digit:04}"));
        }
        fraction.truncate(dscale);
    }

    let mut text = integer;
    if !fraction.is_empty() {
        text.push('.');
        text.push_str(&fraction);
    }
    if sign == 0x4000 && text.chars().any(|ch| ch != '0' && ch != '.') {
        text.insert(0, '-');
    }
    Ok(text)
}

fn max_parameter(sql: &str) -> usize {
    let bytes = sql.as_bytes();
    let mut index = 0usize;
    let mut max = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' => skip_single_quote(bytes, &mut index),
            b'"' => skip_double_quote(bytes, &mut index),
            b'-' if bytes.get(index + 1) == Some(&b'-') => skip_line_comment(bytes, &mut index),
            b'/' if bytes.get(index + 1) == Some(&b'*') => skip_block_comment(bytes, &mut index),
            b'$' => {
                if let Some(end) = dollar_quote_end(bytes, index) {
                    index = end;
                } else {
                    let mut end = index + 1;
                    while end < bytes.len() && bytes[end].is_ascii_digit() {
                        end += 1;
                    }
                    if end > index + 1 {
                        if let Ok(value) = sql[index + 1..end].parse::<usize>() {
                            max = max.max(value);
                        }
                    }
                    index = end;
                }
            }
            _ => index += 1,
        }
    }
    max
}

fn skip_single_quote(bytes: &[u8], index: &mut usize) {
    *index += 1;
    while *index < bytes.len() {
        if bytes[*index] == b'\'' {
            if bytes.get(*index + 1) == Some(&b'\'') {
                *index += 2;
            } else {
                *index += 1;
                return;
            }
        } else {
            *index += 1;
        }
    }
}

fn skip_double_quote(bytes: &[u8], index: &mut usize) {
    *index += 1;
    while *index < bytes.len() {
        if bytes[*index] == b'"' {
            if bytes.get(*index + 1) == Some(&b'"') {
                *index += 2;
            } else {
                *index += 1;
                return;
            }
        } else {
            *index += 1;
        }
    }
}

fn skip_line_comment(bytes: &[u8], index: &mut usize) {
    *index += 2;
    while *index < bytes.len() && bytes[*index] != b'\n' {
        *index += 1;
    }
}

fn skip_block_comment(bytes: &[u8], index: &mut usize) {
    *index += 2;
    let mut depth = 1usize;
    while *index < bytes.len() {
        if bytes[*index] == b'/' && bytes.get(*index + 1) == Some(&b'*') {
            depth += 1;
            *index += 2;
        } else if bytes[*index] == b'*' && bytes.get(*index + 1) == Some(&b'/') {
            depth -= 1;
            *index += 2;
            if depth == 0 {
                return;
            }
        } else {
            *index += 1;
        }
    }
}

fn dollar_quote_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    let mut tag_end = start + 1;
    if bytes.get(tag_end) == Some(&b'$') {
        tag_end += 1;
    } else {
        if !bytes.get(tag_end).is_some_and(u8::is_ascii_alphabetic)
            && bytes.get(tag_end) != Some(&b'_')
        {
            return None;
        }
        tag_end += 1;
        while bytes
            .get(tag_end)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            tag_end += 1;
        }
        if bytes.get(tag_end) != Some(&b'$') {
            return None;
        }
        tag_end += 1;
    }
    let delimiter = &bytes[start..tag_end];
    bytes[tag_end..]
        .windows(delimiter.len())
        .position(|window| window == delimiter)
        .map(|offset| tag_end + offset + delimiter.len())
}

fn split_sql(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut statements = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' => skip_single_quote(bytes, &mut index),
            b'"' => skip_double_quote(bytes, &mut index),
            b'-' if bytes.get(index + 1) == Some(&b'-') => skip_line_comment(bytes, &mut index),
            b'/' if bytes.get(index + 1) == Some(&b'*') => skip_block_comment(bytes, &mut index),
            b'$' => {
                if let Some(end) = dollar_quote_end(bytes, index) {
                    index = end;
                } else {
                    index += 1;
                }
            }
            b';' => {
                let statement = sql[start..index].trim();
                if has_sql(statement) {
                    statements.push(statement.to_string());
                }
                index += 1;
                start = index;
            }
            _ => index += 1,
        }
    }
    let statement = sql[start..].trim();
    if has_sql(statement) {
        statements.push(statement.to_string());
    }
    statements
}

fn has_sql(sql: &str) -> bool {
    let bytes = sql.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            byte if byte.is_ascii_whitespace() => index += 1,
            b'-' if bytes.get(index + 1) == Some(&b'-') => skip_line_comment(bytes, &mut index),
            b'/' if bytes.get(index + 1) == Some(&b'*') => skip_block_comment(bytes, &mut index),
            _ => return true,
        }
    }
    false
}

struct MessageReader<'a> {
    payload: &'a [u8],
    offset: usize,
}

impl<'a> MessageReader<'a> {
    fn new(payload: &'a [u8]) -> Self {
        Self { payload, offset: 0 }
    }

    fn cstring(&mut self) -> Result<String, ProtocolError> {
        let end = self.payload[self.offset..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|position| self.offset + position)
            .ok_or_else(|| ProtocolError::new("08P01", "unterminated string in message"))?;
        let value = std::str::from_utf8(&self.payload[self.offset..end])
            .map_err(|_| ProtocolError::new("22021", "invalid UTF-8 in protocol message"))?
            .to_string();
        self.offset = end + 1;
        Ok(value)
    }

    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.bytes(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ProtocolError> {
        Ok(u16::from_be_bytes(
            self.bytes(2)?.try_into().expect("length checked"),
        ))
    }

    fn i16(&mut self) -> Result<i16, ProtocolError> {
        Ok(i16::from_be_bytes(
            self.bytes(2)?.try_into().expect("length checked"),
        ))
    }

    fn u32(&mut self) -> Result<u32, ProtocolError> {
        Ok(u32::from_be_bytes(
            self.bytes(4)?.try_into().expect("length checked"),
        ))
    }

    fn i32(&mut self) -> Result<i32, ProtocolError> {
        Ok(i32::from_be_bytes(
            self.bytes(4)?.try_into().expect("length checked"),
        ))
    }

    fn bytes(&mut self, length: usize) -> Result<&'a [u8], ProtocolError> {
        let end = self
            .offset
            .checked_add(length)
            .filter(|end| *end <= self.payload.len())
            .ok_or_else(|| ProtocolError::new("08P01", "message is truncated"))?;
        let bytes = &self.payload[self.offset..end];
        self.offset = end;
        Ok(bytes)
    }

    fn finish(&self) -> Result<(), ProtocolError> {
        if self.offset == self.payload.len() {
            Ok(())
        } else {
            Err(ProtocolError::new(
                "08P01",
                "trailing bytes in protocol message",
            ))
        }
    }
}

/// 把会话里「已提交」的订阅与通知同步到 hub：
/// 订阅按差集增删，通知在提交后立即投递（PG：NOTIFY 在事务提交时生效）。
fn flush_notifications(
    hub: &NotifyHub,
    writer: &WireWriter,
    connection: u32,
    session: &mut Session,
    subscriptions: &mut std::collections::HashSet<String>,
) -> std::io::Result<()> {
    let current: std::collections::HashSet<String> =
        session.listened_channels().into_iter().collect();
    for channel in current.difference(subscriptions) {
        hub.listen(channel, connection, writer);
    }
    for channel in subscriptions.difference(&current) {
        hub.unlisten(Some(channel), connection);
    }
    *subscriptions = current;
    for (channel, payload) in session.take_notifications() {
        hub.notify(&channel, &payload, std::process::id() as i32);
    }
    Ok(())
}

#[derive(Debug)]
enum CopyError {
    Protocol(ProtocolError),
    Io(io::Error),
}

impl From<ProtocolError> for CopyError {
    fn from(error: ProtocolError) -> Self {
        CopyError::Protocol(error)
    }
}

impl From<io::Error> for CopyError {
    fn from(error: io::Error) -> Self {
        CopyError::Io(error)
    }
}

/// 协议层只接管 `COPY ... STDIN/STDOUT`；文件形式与解析错误都交给 SQL 层。
fn parse_protocol_copy(sql: &str) -> Option<CopyStatement> {
    let trimmed = sql.trim_start();
    if !trimmed
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("copy "))
    {
        return None;
    }
    parse_copy(trimmed)
        .ok()
        .flatten()
        .filter(|copy| copy.path.is_none())
}

fn handle_copy(
    reader: &mut ConnectionReader,
    writer: &WireWriter,
    session: &mut Session,
    copy: &CopyStatement,
) -> Result<(), CopyError> {
    if copy.to {
        copy_to_stdout(writer, session, copy)
    } else {
        copy_from_stdin(reader, writer, session, copy)
    }
}

fn copy_columns(
    session: &mut Session,
    copy: &CopyStatement,
) -> Result<Vec<ColumnInfo>, ProtocolError> {
    let projection = if copy.columns.is_empty() {
        "*".to_string()
    } else {
        copy.columns.join(", ")
    };
    let sql = format!("SELECT {projection} FROM {} LIMIT 0", copy.table);
    let result = session
        .execute(&sql, &[])
        .map_err(ProtocolError::from_sql)?;
    Ok(result.columns)
}

fn copy_from_stdin(
    reader: &mut ConnectionReader,
    writer: &WireWriter,
    session: &mut Session,
    copy: &CopyStatement,
) -> Result<(), CopyError> {
    let columns = copy_columns(session, copy)?;
    let names: Vec<String> = columns.iter().map(|column| column.name.clone()).collect();
    let placeholders = (1..=names.len())
        .map(|index| format!("${index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let insert = format!(
        "INSERT INTO {} ({}) VALUES ({})",
        copy.table,
        names.join(", "),
        placeholders
    );

    let mut response = vec![0u8];
    response.extend_from_slice(&(columns.len() as u16).to_be_bytes());
    for _ in &columns {
        response.extend_from_slice(&0i16.to_be_bytes());
    }
    writer.message(b'G', &response)?;

    let mut buffer = Vec::new();
    let mut inserted = 0u64;
    let mut failure: Option<ProtocolError> = None;
    let csv = copy.options.format == CopyFormat::Csv;
    loop {
        let Some((kind, payload)) = reader.read_typed()? else {
            return Err(CopyError::Protocol(ProtocolError::new(
                "08006",
                "connection closed during COPY",
            )));
        };
        match kind {
            b'd' => {
                if failure.is_some() {
                    continue;
                }
                buffer.extend_from_slice(&payload);
                // 文本格式逐行处理；CSV 允许引号内换行，先整体缓冲。
                if !csv {
                    while let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
                        let line = buffer[..position].to_vec();
                        buffer.drain(..=position);
                        if let Err(error) = insert_text_copy_line(
                            session,
                            &insert,
                            &columns,
                            &line,
                            &copy.options,
                            &mut inserted,
                        ) {
                            failure = Some(error);
                            break;
                        }
                    }
                }
            }
            b'c' => {
                if failure.is_none() {
                    if csv {
                        let text = String::from_utf8_lossy(&buffer).into_owned();
                        match dayudb::copy::parse_csv(&text, &copy.options) {
                            Ok(records) => {
                                let records: Vec<_> = if copy.options.header {
                                    records.into_iter().skip(1).collect()
                                } else {
                                    records
                                };
                                for fields in records {
                                    if let Err(error) = insert_copy_record(
                                        session,
                                        &insert,
                                        &columns,
                                        &fields,
                                        &mut inserted,
                                    ) {
                                        failure = Some(error);
                                        break;
                                    }
                                }
                            }
                            Err(error) => failure = Some(ProtocolError::from_sql(error)),
                        }
                    } else if !buffer.is_empty() {
                        let line = std::mem::take(&mut buffer);
                        if let Err(error) = insert_text_copy_line(
                            session,
                            &insert,
                            &columns,
                            &line,
                            &copy.options,
                            &mut inserted,
                        ) {
                            failure = Some(error);
                        }
                    }
                }
                break;
            }
            b'f' => {
                let message = String::from_utf8_lossy(&payload).into_owned();
                failure = Some(ProtocolError::new("57014", message));
                break;
            }
            b'X' => return Ok(()),
            _ => {
                failure = Some(ProtocolError::new(
                    "08P01",
                    "unexpected message during COPY",
                ));
                break;
            }
        }
    }
    match failure {
        Some(error) => {
            write_error(writer, &ErrorInfo::from_protocol(&error), None)?;
            Err(CopyError::Protocol(error))
        }
        None => {
            write_command_complete(writer, &format!("COPY {inserted}"))?;
            Ok(())
        }
    }
}

fn insert_text_copy_line(
    session: &mut Session,
    insert: &str,
    columns: &[ColumnInfo],
    line: &[u8],
    options: &CopyOptions,
    inserted: &mut u64,
) -> Result<(), ProtocolError> {
    let text = std::str::from_utf8(line)
        .map_err(|_| ProtocolError::new("22021", "invalid UTF-8 in COPY data"))?;
    let fields = dayudb::copy::parse_text_line(text, options);
    insert_copy_record(session, insert, columns, &fields, inserted)
}

fn insert_copy_record(
    session: &mut Session,
    insert: &str,
    columns: &[ColumnInfo],
    fields: &[Option<String>],
    inserted: &mut u64,
) -> Result<(), ProtocolError> {
    if fields.len() != columns.len() {
        return Err(ProtocolError::new(
            "22P04",
            format!(
                "extra or missing columns: expected {}, got {}",
                columns.len(),
                fields.len()
            ),
        ));
    }
    let mut values = Vec::with_capacity(fields.len());
    for (field, column) in fields.iter().zip(columns) {
        match field {
            None => values.push(Value::Null),
            Some(text) => values.push(parse_text_parameter(text.as_bytes(), type_oid(column.ty))?),
        }
    }
    session
        .execute(insert, &values)
        .map_err(ProtocolError::from_sql)?;
    *inserted += 1;
    Ok(())
}

fn copy_to_stdout(
    writer: &WireWriter,
    session: &mut Session,
    copy: &CopyStatement,
) -> Result<(), CopyError> {
    let columns = copy_columns(session, copy)?;
    let names: Vec<String> = columns.iter().map(|column| column.name.clone()).collect();
    let sql = format!("SELECT {} FROM {}", names.join(", "), copy.table);
    let result = session
        .execute(&sql, &[])
        .map_err(ProtocolError::from_sql)?;

    let mut response = vec![0u8];
    response.extend_from_slice(&(result.columns.len() as u16).to_be_bytes());
    for _ in &result.columns {
        response.extend_from_slice(&0i16.to_be_bytes());
    }
    writer.message(b'H', &response)?;
    if copy.options.header {
        let fields: Vec<Option<String>> = names.iter().map(|name| Some(name.clone())).collect();
        let mut payload = copy_line(&fields, &copy.options).into_bytes();
        payload.push(b'\n');
        writer.message(b'd', &payload)?;
    }
    for row in &result.rows {
        let fields: Vec<Option<String>> = row
            .iter()
            .map(|value| {
                if value.is_null() {
                    None
                } else {
                    Some(value.format())
                }
            })
            .collect();
        let mut payload = copy_line(&fields, &copy.options).into_bytes();
        payload.push(b'\n');
        writer.message(b'd', &payload)?;
    }
    writer.message(b'c', &[])?;
    write_command_complete(writer, &format!("COPY {}", result.rows.len()))?;
    Ok(())
}

fn copy_line(fields: &[Option<String>], options: &CopyOptions) -> String {
    match options.format {
        CopyFormat::Csv => dayudb::copy::write_csv_line(fields, options),
        CopyFormat::Text => dayudb::copy::write_text_line(fields, options),
    }
}

fn startup_parameters(payload: &[u8]) -> HashMap<String, String> {
    let mut params = HashMap::new();
    let mut offset = 0;
    while offset < payload.len() {
        let key = cstring(payload, offset);
        offset += key.len() + 1;
        if key.is_empty() {
            break;
        }
        let value = cstring(payload, offset);
        offset += value.len() + 1;
        params.insert(key, value);
    }
    params
}

fn read_typed<R: Read>(stream: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut kind = [0u8; 1];
    match stream.read_exact(&mut kind) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut length = [0u8; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if !(4..=MAX_MESSAGE).contains(&length) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid message length",
        ));
    }
    let mut payload = vec![0u8; length - 4];
    stream.read_exact(&mut payload)?;
    Ok(Some((kind[0], payload)))
}

fn write_message<W: Write>(stream: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> {
    stream.write_all(&[kind])?;
    stream.write_all(&((payload.len() + 4) as u32).to_be_bytes())?;
    stream.write_all(payload)
}

fn write_error_raw<W: Write>(
    stream: &mut W,
    sqlstate: &str,
    message: &str,
    position: Option<usize>,
) -> io::Result<()> {
    let mut payload = Vec::new();
    payload.push(b'S');
    payload.extend_from_slice(b"ERROR\0");
    payload.push(b'C');
    payload.extend_from_slice(sqlstate.as_bytes());
    payload.push(0);
    payload.push(b'M');
    payload.extend_from_slice(message.as_bytes());
    payload.push(0);
    if let Some(position) = position {
        payload.push(b'P');
        payload.extend_from_slice(position.to_string().as_bytes());
        payload.push(0);
    }
    payload.push(0);
    write_message(stream, b'E', &payload)
}

fn write_ready_raw<W: Write>(stream: &mut W, status: u8) -> io::Result<()> {
    write_message(stream, b'Z', &[status])
}

fn write_ready(writer: &WireWriter, status: u8) -> io::Result<()> {
    writer.message(b'Z', &[status])
}

struct ErrorInfo {
    sqlstate: String,
    message: String,
    detail: Option<String>,
    hint: Option<String>,
    position: Option<usize>,
}

impl ErrorInfo {
    fn from_sql(error: &dayudb::Error) -> Self {
        Self {
            sqlstate: error.sqlstate().to_string(),
            message: error.to_string(),
            detail: error.detail().map(str::to_string),
            hint: error.hint().map(str::to_string),
            position: error.position(),
        }
    }

    fn from_protocol(error: &ProtocolError) -> Self {
        Self {
            sqlstate: error.sqlstate.clone(),
            message: error.message.clone(),
            detail: None,
            hint: None,
            position: None,
        }
    }
}

/// `ErrorResponse.P` 是 1-based 字符位置；解析器给的是字节偏移。
fn char_position(sql: Option<&str>, byte: usize) -> usize {
    sql.and_then(|sql| sql.get(..byte))
        .map_or(byte + 1, |prefix| prefix.chars().count() + 1)
}

fn write_error(writer: &WireWriter, info: &ErrorInfo, sql: Option<&str>) -> io::Result<()> {
    let mut payload = Vec::new();
    for (tag, value) in [
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', info.sqlstate.as_str()),
        (b'M', info.message.as_str()),
    ] {
        payload.push(tag);
        payload.extend_from_slice(value.as_bytes());
        payload.push(0);
    }
    if let Some(detail) = &info.detail {
        payload.push(b'D');
        payload.extend_from_slice(detail.as_bytes());
        payload.push(0);
    }
    if let Some(hint) = &info.hint {
        payload.push(b'H');
        payload.extend_from_slice(hint.as_bytes());
        payload.push(0);
    }
    if let Some(position) = info.position {
        payload.push(b'P');
        payload.extend_from_slice(char_position(sql, position).to_string().as_bytes());
        payload.push(0);
    }
    payload.push(0);
    writer.message(b'E', &payload)
}

fn write_result(
    writer: &WireWriter,
    sql: &str,
    result: &QueryResult,
    formats: &[i16],
    send_row_description: bool,
) -> io::Result<()> {
    if send_row_description && !result.columns.is_empty() {
        write_row_description(writer, &result.columns, formats)?;
    }
    for row in &result.rows {
        write_data_row(writer, row, &result.columns, formats)?;
    }
    write_command_complete(writer, &command_tag(sql, result))
}

fn write_command_complete(writer: &WireWriter, tag: &str) -> io::Result<()> {
    let mut payload = tag.as_bytes().to_vec();
    payload.push(0);
    writer.message(b'C', &payload)
}

fn write_row_description(
    writer: &WireWriter,
    columns: &[ColumnInfo],
    formats: &[i16],
) -> io::Result<()> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&(columns.len() as u16).to_be_bytes());
    for (index, column) in columns.iter().enumerate() {
        payload.extend_from_slice(column.name.as_bytes());
        payload.push(0);
        payload.extend_from_slice(&0u32.to_be_bytes());
        payload.extend_from_slice(&0i16.to_be_bytes());
        payload.extend_from_slice(&column_oid(column).to_be_bytes());
        payload.extend_from_slice(&column_size(column).to_be_bytes());
        payload.extend_from_slice(&column_modifier(column).to_be_bytes());
        payload.extend_from_slice(&format_code(formats, index).to_be_bytes());
    }
    writer.message(b'T', &payload)
}

fn write_data_row(
    writer: &WireWriter,
    row: &[Value],
    columns: &[ColumnInfo],
    formats: &[i16],
) -> io::Result<()> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&(row.len() as u16).to_be_bytes());
    for (index, value) in row.iter().enumerate() {
        if value.is_null() {
            payload.extend_from_slice(&(-1i32).to_be_bytes());
            continue;
        }
        let bytes = if format_code(formats, index) == 1 {
            encode_binary(value, columns[index].ty, column_oid(&columns[index]))?
        } else {
            value.format().into_bytes()
        };
        payload.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
        payload.extend_from_slice(&bytes);
    }
    writer.message(b'D', &payload)
}

fn write_parameter_description(writer: &WireWriter, oids: &[u32]) -> io::Result<()> {
    let mut payload = (oids.len() as u16).to_be_bytes().to_vec();
    for oid in oids {
        payload.extend_from_slice(&oid.to_be_bytes());
    }
    writer.message(b't', &payload)
}

fn column_oid(column: &ColumnInfo) -> u32 {
    match &column.declared.name {
        Some(name) => dayudb::declared_oid(name, column.ty),
        None => type_oid(column.ty),
    }
}

fn column_size(column: &ColumnInfo) -> i16 {
    match &column.declared.name {
        Some(name) => dayudb::declared_size(name, column.ty),
        None => type_size(column.ty),
    }
}

fn column_modifier(column: &ColumnInfo) -> i32 {
    if column.declared.is_declared() {
        column.declared.modifier
    } else {
        type_modifier(column.ty)
    }
}

fn type_oid(ty: ColumnType) -> u32 {
    match ty {
        ColumnType::BigInt => 20,
        ColumnType::Double => 701,
        ColumnType::Numeric { .. } => 1700,
        ColumnType::Text => 25,
        ColumnType::Boolean => 16,
        ColumnType::Date => 1082,
        ColumnType::Time => 1083,
        ColumnType::Timestamp => 1114,
        ColumnType::TimestampTz => 1184,
        ColumnType::Interval => 1186,
        ColumnType::Bytea => 17,
        ColumnType::Jsonb => 3802,
        ColumnType::Uuid => 2950,
        ColumnType::Array(kind) => match kind {
            dayudb::ArrayKind::Text => 1009,
            dayudb::ArrayKind::BigInt => 1016,
            dayudb::ArrayKind::Int => 1007,
            dayudb::ArrayKind::Boolean => 1000,
            dayudb::ArrayKind::Double => 1022,
        },
    }
}

fn type_size(ty: ColumnType) -> i16 {
    match ty {
        ColumnType::BigInt | ColumnType::Double => 8,
        ColumnType::Numeric { .. } | ColumnType::Text | ColumnType::Bytea | ColumnType::Jsonb => -1,
        ColumnType::Uuid => 16,
        ColumnType::Boolean => 1,
        ColumnType::Date => 4,
        ColumnType::Time | ColumnType::Timestamp | ColumnType::TimestampTz => 8,
        ColumnType::Interval => 16,
        ColumnType::Array(_) => -1,
    }
}

fn type_modifier(ty: ColumnType) -> i32 {
    match ty {
        ColumnType::Numeric { precision, scale } => {
            ((i32::from(precision) << 16) | i32::from(scale)) + 4
        }
        _ => -1,
    }
}

fn binary_i64(value: &Value) -> i64 {
    match value {
        Value::BigInt(number) => *number,
        other => parse_i64(&other.format()),
    }
}

fn command_tag(sql: &str, result: &QueryResult) -> String {
    let mut words = sql.split_whitespace().map(str::to_ascii_uppercase);
    let keyword = words.next().unwrap_or_default();
    match keyword.as_str() {
        "SELECT" => format!("SELECT {}", result.rows.len()),
        "INSERT" => format!("INSERT 0 {}", result.affected),
        "UPDATE" => format!("UPDATE {}", result.affected),
        "DELETE" => format!("DELETE {}", result.affected),
        "CREATE" | "DROP" | "ALTER" => {
            let object = words.next().unwrap_or_default();
            format!("{keyword} {object}")
        }
        "BEGIN" | "START" => "BEGIN".into(),
        "COMMIT" => "COMMIT".into(),
        "ROLLBACK" => "ROLLBACK".into(),
        "SAVEPOINT" => "SAVEPOINT".into(),
        "RELEASE" => "RELEASE".into(),
        "SET" => "SET".into(),
        "SHOW" => "SHOW".into(),
        "RESET" => "RESET".into(),
        "ANALYZE" => "ANALYZE".into(),
        "GRANT" => "GRANT".into(),
        "REVOKE" => "REVOKE".into(),
        "BACKUP" => "BACKUP SNAPSHOT".into(),
        "TRUNCATE" => "TRUNCATE TABLE".into(),
        "LISTEN" => "LISTEN".into(),
        "UNLISTEN" => "UNLISTEN".into(),
        "NOTIFY" => "NOTIFY".into(),
        "EXPLAIN" => "EXPLAIN".into(),
        "PREPARE" => "PREPARE".into(),
        "EXECUTE" => "EXECUTE".into(),
        "DEALLOCATE" => "DEALLOCATE".into(),
        "DECLARE" => "DECLARE CURSOR".into(),
        "FETCH" => format!("FETCH {}", result.rows.len()),
        "MOVE" => format!("MOVE {}", result.affected),
        "CLOSE" => "CLOSE CURSOR".into(),
        _ => "OK".into(),
    }
}

/// PostgreSQL `array_send`：`ndim | hasnull | elemtype | dim | lbound | 元素*`。
fn encode_array_binary(value: &Value, kind: ArrayKind) -> io::Result<Vec<u8>> {
    let items = match value {
        Value::Null => Vec::new(),
        other => parse_array_literal(&other.format())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?,
    };
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&1i32.to_be_bytes());
    let has_null = items.iter().any(Option::is_none);
    bytes.extend_from_slice(&i32::from(has_null).to_be_bytes());
    bytes.extend_from_slice(&kind.element_oid().to_be_bytes());
    bytes.extend_from_slice(&(items.len() as i32).to_be_bytes());
    bytes.extend_from_slice(&1i32.to_be_bytes());
    for item in &items {
        match item {
            None => bytes.extend_from_slice(&(-1i32).to_be_bytes()),
            Some(raw) => {
                let payload = encode_array_element(raw, kind)?;
                bytes.extend_from_slice(&(payload.len() as i32).to_be_bytes());
                bytes.extend_from_slice(&payload);
            }
        }
    }
    Ok(bytes)
}

fn encode_array_element(raw: &str, kind: ArrayKind) -> io::Result<Vec<u8>> {
    match kind {
        ArrayKind::Text => Ok(raw.as_bytes().to_vec()),
        ArrayKind::BigInt => raw
            .parse::<i64>()
            .map(|number| number.to_be_bytes().to_vec())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid bigint element")),
        ArrayKind::Int => raw
            .parse::<i32>()
            .map(|number| number.to_be_bytes().to_vec())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid int element")),
        ArrayKind::Boolean => Ok(vec![u8::from(
            raw.eq_ignore_ascii_case("true") || raw.eq_ignore_ascii_case("t") || raw == "1",
        )]),
        ArrayKind::Double => raw
            .parse::<f64>()
            .map(|number| number.to_bits().to_be_bytes().to_vec())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid float element")),
    }
}

/// PostgreSQL `array_recv`：只接受一维数组，返回规范文本字面量。
fn decode_array_binary(
    bytes: &[u8],
    kind: ArrayKind,
    fallback_oid: u32,
) -> Result<Value, ProtocolError> {
    let invalid = || ProtocolError::new("22P02", "invalid binary array input");
    if bytes.len() < 12 {
        return Err(invalid());
    }
    let ndim = i32::from_be_bytes(bytes[0..4].try_into().expect("length checked"));
    let _has_null = i32::from_be_bytes(bytes[4..8].try_into().expect("length checked"));
    let _elem_oid = u32::from_be_bytes(bytes[8..12].try_into().expect("length checked"));
    if ndim == 0 {
        return Ok(Value::Text("{}".to_string()));
    }
    if ndim != 1 {
        return Err(ProtocolError::new(
            "0A000",
            "multi-dimensional binary arrays are not supported",
        ));
    }
    if bytes.len() < 20 {
        return Err(invalid());
    }
    let count = i32::from_be_bytes(bytes[12..16].try_into().expect("length checked"));
    if count < 0 {
        return Err(invalid());
    }
    let mut offset = 20usize;
    let mut items = Vec::new();
    for _ in 0..count {
        if bytes.len() < offset + 4 {
            return Err(invalid());
        }
        let len = i32::from_be_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .expect("length checked"),
        );
        offset += 4;
        if len < 0 {
            items.push(Value::Null);
            continue;
        }
        let len = len as usize;
        if bytes.len() < offset + len {
            return Err(invalid());
        }
        let payload = &bytes[offset..offset + len];
        offset += len;
        items.push(decode_array_element(payload, kind, fallback_oid)?);
    }
    Ok(Value::Text(dayudb::array_literal(&items)))
}

fn decode_array_element(
    payload: &[u8],
    kind: ArrayKind,
    _fallback_oid: u32,
) -> Result<Value, ProtocolError> {
    let invalid = || ProtocolError::new("22P02", "invalid binary array element");
    match kind {
        ArrayKind::Text => std::str::from_utf8(payload)
            .map(|text| Value::Text(text.to_string()))
            .map_err(|_| ProtocolError::new("22021", "invalid UTF-8 array element")),
        ArrayKind::BigInt if payload.len() == 8 => Ok(Value::BigInt(i64::from_be_bytes(
            payload.try_into().expect("length checked"),
        ))),
        ArrayKind::Int if payload.len() == 4 => Ok(Value::BigInt(i32::from_be_bytes(
            payload.try_into().expect("length checked"),
        ) as i64)),
        ArrayKind::Boolean if payload.len() == 1 => Ok(Value::Boolean(payload[0] != 0)),
        ArrayKind::Double if payload.len() == 8 => Ok(Value::Double(f64::from_bits(
            u64::from_be_bytes(payload.try_into().expect("length checked")),
        ))),
        _ => Err(invalid()),
    }
}

fn encode_binary(value: &Value, ty: ColumnType, oid: u32) -> io::Result<Vec<u8>> {
    if let ColumnType::Array(kind) = ty {
        return encode_array_binary(value, kind);
    }
    let mut bytes = Vec::new();
    // 声明类型优先：int2/int4/float4/oid 家族的线格式与规范类型不同。
    match oid {
        21 => {
            let number = binary_i64(value);
            let narrowed = i16::try_from(number).unwrap_or(0);
            bytes.extend_from_slice(&narrowed.to_be_bytes());
            return Ok(bytes);
        }
        23 | 26 | 24 | 2205 | 2206 | 4089 | 4096 => {
            let number = binary_i64(value);
            let narrowed = i32::try_from(number).unwrap_or(0);
            bytes.extend_from_slice(&narrowed.to_be_bytes());
            return Ok(bytes);
        }
        700 => {
            let number = match value {
                Value::Double(number) => *number,
                Value::BigInt(number) => *number as f64,
                other => other.format().parse::<f64>().unwrap_or(0.0),
            };
            bytes.extend_from_slice(&(number as f32).to_bits().to_be_bytes());
            return Ok(bytes);
        }
        1042 | 1043 => {
            bytes.extend_from_slice(value.format().as_bytes());
            return Ok(bytes);
        }
        _ => {}
    }
    match ty {
        ColumnType::BigInt => {
            let number = binary_i64(value);
            bytes.extend_from_slice(&number.to_be_bytes());
        }
        ColumnType::Double => {
            let number = match value {
                Value::Double(number) => *number,
                Value::BigInt(number) => *number as f64,
                other => other.format().parse::<f64>().unwrap_or(0.0),
            };
            bytes.extend_from_slice(&number.to_bits().to_be_bytes());
        }
        ColumnType::Numeric { .. } => {
            let text = match value {
                Value::Numeric(number) => number.to_plain_string(),
                other => other.format(),
            };
            bytes.extend_from_slice(&encode_numeric(&text)?);
        }
        ColumnType::Text | ColumnType::Array(_) => {
            bytes.extend_from_slice(value.format().as_bytes())
        }
        ColumnType::Boolean => {
            let truth = match value {
                Value::Boolean(value) => *value,
                other => matches!(other.format().as_str(), "t" | "true" | "1"),
            };
            bytes.push(u8::from(truth));
        }
        ColumnType::Date => {
            let days = match value {
                Value::Date(days) => *days,
                other => parse_date(&other.format()).unwrap_or(0),
            };
            bytes.extend_from_slice(&days.to_be_bytes());
        }
        ColumnType::Time => {
            let micros = match value {
                Value::Time(micros) => *micros,
                other => parse_time(&other.format()).unwrap_or(0),
            };
            bytes.extend_from_slice(&micros.to_be_bytes());
        }
        ColumnType::Timestamp | ColumnType::TimestampTz => {
            let micros = match value {
                Value::Timestamp(micros) | Value::TimestampTz(micros) => *micros,
                other => parse_timestamp(&other.format()).unwrap_or(0),
            };
            bytes.extend_from_slice(&micros.to_be_bytes());
        }
        ColumnType::Interval => match value {
            Value::Interval {
                months,
                days,
                micros,
            } => {
                // PostgreSQL interval_send: time(int64), day(int32), month(int32)。
                bytes.extend_from_slice(&micros.to_be_bytes());
                bytes.extend_from_slice(&days.to_be_bytes());
                bytes.extend_from_slice(&months.to_be_bytes());
            }
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("cannot encode {} as binary interval", other.type_name()),
                ))
            }
        },
        ColumnType::Bytea => match value {
            Value::Bytea(data) => bytes.extend_from_slice(data),
            other => bytes.extend_from_slice(&parse_bytea(&other.format()).unwrap_or_default()),
        },
        ColumnType::Jsonb => {
            // PostgreSQL jsonb_send: version 1 后跟文本表示。
            bytes.push(1);
            match value {
                Value::Jsonb(json) => bytes.extend_from_slice(json.to_canonical().as_bytes()),
                other => bytes.extend_from_slice(other.format().as_bytes()),
            }
        }
        ColumnType::Uuid => {
            let text = value.format().replace('-', "");
            for index in (0..text.len()).step_by(2) {
                let byte = u8::from_str_radix(&text[index..index + 2], 16).unwrap_or(0);
                bytes.push(byte);
            }
        }
    }
    Ok(bytes)
}

fn parse_i64(text: &str) -> i64 {
    text.parse().unwrap_or(0)
}

fn encode_numeric(text: &str) -> io::Result<Vec<u8>> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("nan") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "numeric NaN is not supported",
        ));
    }
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (integer, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let integer = integer.trim_start_matches('0');

    let mut groups: Vec<i16> = Vec::new();
    let mut integer_groups = 0i32;
    if !integer.is_empty() {
        let mut end = integer.len();
        while end > 0 {
            let start = end.saturating_sub(4);
            let group = integer[start..end].parse::<i16>().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid numeric integer part")
            })?;
            groups.push(group);
            end = start;
        }
        groups.reverse();
        integer_groups = groups.len() as i32;
    }

    if !fraction.is_empty() {
        let mut padded = fraction.to_string();
        while padded.len() % 4 != 0 {
            padded.push('0');
        }
        for chunk in padded.as_bytes().chunks(4) {
            let group = std::str::from_utf8(chunk)
                .ok()
                .and_then(|part| part.parse::<i16>().ok())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid numeric fraction part")
                })?;
            groups.push(group);
        }
    }

    let mut weight = integer_groups - 1;
    while groups.first() == Some(&0) {
        groups.remove(0);
        weight -= 1;
    }
    while groups.last() == Some(&0) {
        groups.pop();
    }
    if groups.is_empty() {
        weight = 0;
    }

    let dscale = u16::try_from(fraction.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "numeric scale too large"))?;
    let ndigits = i16::try_from(groups.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "numeric too large"))?;
    let weight = i16::try_from(weight)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "numeric weight out of range"))?;
    let sign = if negative && !groups.is_empty() {
        0x4000u16
    } else {
        0u16
    };

    let mut bytes = Vec::with_capacity(8 + groups.len() * 2);
    bytes.extend_from_slice(&ndigits.to_be_bytes());
    bytes.extend_from_slice(&weight.to_be_bytes());
    bytes.extend_from_slice(&sign.to_be_bytes());
    bytes.extend_from_slice(&dscale.to_be_bytes());
    for group in groups {
        bytes.extend_from_slice(&group.to_be_bytes());
    }
    Ok(bytes)
}

fn cstring(payload: &[u8], offset: usize) -> String {
    let end = payload[offset..]
        .iter()
        .position(|byte| *byte == 0)
        .map_or(payload.len(), |position| offset + position);
    String::from_utf8_lossy(&payload[offset..end]).into_owned()
}

fn read_i32(payload: &[u8], offset: &mut usize) -> i32 {
    let value = i32::from_be_bytes(
        payload[*offset..*offset + 4]
            .try_into()
            .expect("length checked"),
    );
    *offset += 4;
    value
}

fn startup_handshake<S: Read + Write>(
    stream: &mut S,
    auth: &AuthConfig,
    startup_payload: &[u8],
) -> io::Result<(bool, Option<u32>, String)> {
    let params = startup_parameters(startup_payload);
    let user = params
        .get("user")
        .cloned()
        .filter(|user| !user.is_empty())
        .unwrap_or_else(|| auth.user.clone());
    // 不支持的启动参数必须报错，不能静默忽略（例如逻辑复制、`options=-c ...`）。
    for key in ["options", "replication"] {
        if let Some(value) = params.get(key) {
            let harmless = key == "replication" && matches!(value.as_str(), "false" | "0" | "");
            if !harmless {
                write_error_raw(
                    stream,
                    "0A000",
                    &format!("startup parameter \"{key}\" is not supported"),
                    None,
                )?;
                return Ok((false, None, user));
            }
        }
    }
    if let Some(encoding) = params.get("client_encoding") {
        // 客户端可能把值写成 `'UTF-8'`（asyncpg 就带引号）。
        let encoding = encoding.trim().trim_matches('\'').to_ascii_uppercase();
        if !matches!(encoding.as_str(), "UTF8" | "UTF-8" | "UNICODE") {
            write_error_raw(
                stream,
                "0A000",
                &format!("client_encoding \"{encoding}\" is not supported (UTF8 only)"),
                None,
            )?;
            return Ok((false, None, user));
        }
    }
    // 多用户认证：先看目录里有没有这个角色。
    let mut role_handled = false;
    if let Some(roles) = &auth.roles {
        if let Some(role) = roles.lookup(&user) {
            role_handled = true;
            if !role.login {
                write_error_raw(
                    stream,
                    "28000",
                    &format!("role \"{user}\" is not permitted to log in"),
                    None,
                )?;
                return Ok((false, None, user));
            }
            match role.verifier {
                Some(verifier) => {
                    if !sasl_authenticate_with_verifier(stream, &verifier, &user)? {
                        return Ok((false, None, user));
                    }
                }
                None => {
                    // 角色没有口令：只有 trust 模式（服务端未配置 --password）才放行。
                    if auth.password.is_some() {
                        write_error_raw(
                            stream,
                            "28P01",
                            &format!("password authentication failed for user \"{user}\""),
                            None,
                        )?;
                        return Ok((false, None, user));
                    }
                }
            }
        }
    }
    if !role_handled && auth.password.is_some() && !sasl_authenticate(stream, auth, &user)? {
        return Ok((false, None, user));
    }
    write_message(stream, b'R', &0u32.to_be_bytes())?;
    let application_name = params.get("application_name").cloned().unwrap_or_default();
    for (key, value) in [
        ("server_version", "16.0".to_string()),
        ("server_version_num", "160000".to_string()),
        ("server_encoding", "UTF8".to_string()),
        ("client_encoding", "UTF8".to_string()),
        ("DateStyle", "ISO, MDY".to_string()),
        ("TimeZone", "UTC".to_string()),
        ("integer_datetimes", "on".to_string()),
        ("standard_conforming_strings", "on".to_string()),
        ("IntervalStyle", "postgres".to_string()),
        ("is_superuser", "on".to_string()),
        ("session_authorization", user.clone()),
        ("application_name", application_name),
    ] {
        let mut status = Vec::new();
        status.extend_from_slice(key.as_bytes());
        status.push(0);
        status.extend_from_slice(value.as_bytes());
        status.push(0);
        write_message(stream, b'S', &status)?;
    }
    let secret = BACKEND_SECRET.fetch_add(1, Ordering::Relaxed);
    let mut backend = std::process::id().to_be_bytes().to_vec();
    backend.extend_from_slice(&secret.to_be_bytes());
    write_message(stream, b'K', &backend)?;
    write_ready_raw(stream, b'I')?;
    Ok((true, Some(secret), user))
}

pub fn load_tls_config(
    cert_path: &std::path::Path,
    key_path: &std::path::Path,
) -> io::Result<Arc<rustls::ServerConfig>> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut cert_reader = std::io::BufReader::new(std::fs::File::open(cert_path)?);
    let certs =
        rustls_pemfile::certs(&mut cert_reader).collect::<std::result::Result<Vec<_>, _>>()?;
    let mut key_reader = std::io::BufReader::new(std::fs::File::open(key_path)?);
    let key = rustls_pemfile::private_key(&mut key_reader)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "TLS private key not found"))?;
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    Ok(Arc::new(config))
}

fn read_startup_message<S: Read>(stream: &mut S) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0u8; 4];
    match stream.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_be_bytes(length) as usize;
    if !(8..=MAX_MESSAGE).contains(&length) {
        return Ok(None);
    }
    let mut payload = vec![0u8; length - 4];
    stream.read_exact(&mut payload)?;
    Ok(Some(payload))
}

/// 取消请求注册表中的一个条目；连接结束（Drop）时注销，避免 socket 泄漏。
pub struct CancelRegistration {
    key: (i32, u32),
}

impl Drop for CancelRegistration {
    fn drop(&mut self) {
        cancel_targets()
            .lock()
            .expect("cancel registry poisoned")
            .remove(&self.key);
    }
}

/// 握手结果：会话用户，以及连接期间必须持有的取消注册。
pub struct Handshake {
    pub user: String,
    pub cancel: Option<CancelRegistration>,
}

fn register_cancel(stream: &TcpStream, secret: u32) -> Option<CancelRegistration> {
    let target = stream.try_clone().ok()?;
    let key = (std::process::id() as i32, secret);
    cancel_targets()
        .lock()
        .expect("cancel registry poisoned")
        .insert(key, target);
    Some(CancelRegistration { key })
}

pub fn serve_client(
    stream: TcpStream,
    auth: &AuthConfig,
    database: Arc<Database>,
    hub: Arc<NotifyHub>,
    tls: Option<Arc<rustls::ServerConfig>>,
) -> io::Result<()> {
    let client = stream.peer_addr().ok().map(|address| address.to_string());
    let auth = &auth.clone().with_roles(Arc::clone(&database));
    let Some(config) = tls else {
        let mut stream = stream;
        let Some(handshake) = handshake(&mut stream, auth)? else {
            return Ok(());
        };
        let reader = ConnectionReader::Plain(stream.try_clone()?);
        let writer = WireWriter::new_plain(stream);
        let user = handshake.user.clone();
        let result = serve_connection_io(reader, writer, database, hub, Some(user), client.clone());
        // 连接结束后注销取消注册，释放被注册表持有的 socket。
        drop(handshake);
        return result;
    };

    let mut stream = stream;
    let Some(payload) = read_startup_message(&mut stream)? else {
        return Ok(());
    };
    let code = u32::from_be_bytes(payload[0..4].try_into().expect("length checked"));
    match code {
        80877103 => {
            stream.write_all(b"S")?;
            let connection = rustls::ServerConnection::new(config)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            let mut tls_stream = rustls::StreamOwned::new(connection, stream);
            let Some(startup) = read_startup_message(&mut tls_stream)? else {
                return Ok(());
            };
            let (ok, cancel_secret, user) =
                startup_handshake(&mut tls_stream, auth, &startup[4..])?;
            if !ok {
                return Ok(());
            }
            let rustls::StreamOwned { conn, sock } = tls_stream;
            let registration = cancel_secret.and_then(|secret| register_cancel(&sock, secret));
            let connection = Arc::new(Mutex::new(conn));
            let write_stream = sock.try_clone()?;
            let reader = ConnectionReader::Tls(spawn_tls_reader(Arc::clone(&connection), sock)?);
            let writer = WireWriter::Tls(Arc::new(Mutex::new(TlsWriter {
                connection,
                stream: write_stream,
            })));
            let result =
                serve_connection_io(reader, writer, database, hub, Some(user), client.clone());
            drop(registration);
            result
        }
        80877102 => {
            if payload.len() >= 8 {
                let pid = i32::from_be_bytes(payload[0..4].try_into().expect("length checked"));
                let secret = u32::from_be_bytes(payload[4..8].try_into().expect("length checked"));
                let target = cancel_targets()
                    .lock()
                    .expect("cancel registry poisoned")
                    .remove(&(pid, secret));
                if let Some(target) = target {
                    let _ = target.shutdown(Shutdown::Both);
                }
            }
            Ok(())
        }
        196608 => {
            let (ok, secret, user) = startup_handshake(&mut stream, auth, &payload[4..])?;
            if !ok {
                return Ok(());
            }
            let registration = secret.and_then(|secret| register_cancel(&stream, secret));
            let reader = ConnectionReader::Plain(stream.try_clone()?);
            let writer = WireWriter::new_plain(stream);
            let result =
                serve_connection_io(reader, writer, database, hub, Some(user), client.clone());
            drop(registration);
            result
        }
        _ => {
            write_error_raw(&mut stream, "08P01", "unsupported protocol version", None)?;
            Ok(())
        }
    }
}

pub fn handshake(stream: &mut TcpStream, auth: &AuthConfig) -> io::Result<Option<Handshake>> {
    loop {
        let mut length = [0u8; 4];
        if stream.read_exact(&mut length).is_err() {
            return Ok(None);
        }
        let length = u32::from_be_bytes(length) as usize;
        if !(8..=MAX_MESSAGE).contains(&length) {
            return Ok(None);
        }
        let mut payload = vec![0u8; length - 4];
        stream.read_exact(&mut payload)?;
        let code = u32::from_be_bytes(payload[0..4].try_into().expect("length checked"));
        match code {
            80877103 => {
                // SSLRequest
                stream.write_all(b"N")?;
                continue;
            }
            80877102 => {
                if payload.len() >= 8 {
                    let pid = i32::from_be_bytes(payload[0..4].try_into().expect("length checked"));
                    let secret =
                        u32::from_be_bytes(payload[4..8].try_into().expect("length checked"));
                    let target = cancel_targets()
                        .lock()
                        .expect("cancel registry poisoned")
                        .remove(&(pid, secret));
                    if let Some(target) = target {
                        let _ = target.shutdown(Shutdown::Both);
                    }
                }
                return Ok(None);
            }
            196608 => {
                let (ok, secret, user) = startup_handshake(stream, auth, &payload[4..])?;
                if !ok {
                    return Ok(None);
                }
                let cancel = secret.and_then(|secret| register_cancel(stream, secret));
                return Ok(Some(Handshake { user, cancel }));
            }
            _ => {
                write_error_raw(stream, "08P01", "unsupported protocol version", None)?;
                return Ok(None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_statements() {
        assert_eq!(
            split_sql("SELECT 1; INSERT INTO t VALUES (1);"),
            vec!["SELECT 1", "INSERT INTO t VALUES (1)"]
        );
    }

    #[test]
    fn splits_statements_lexically() {
        assert_eq!(
            split_sql("SELECT 'a;b'; -- comment ;\n SELECT 2"),
            vec!["SELECT 'a;b'", "-- comment ;\n SELECT 2"]
        );
        assert_eq!(
            split_sql("SELECT $$a;b$$; /* ; */ SELECT 1"),
            vec!["SELECT $$a;b$$", "/* ; */ SELECT 1"]
        );
        assert!(split_sql(" ; -- only comment\n").is_empty());
    }

    #[test]
    fn parses_parameters() {
        assert_eq!(parse_param_heuristic("42"), Value::BigInt(42));
        assert_eq!(parse_param_heuristic("1.5"), Value::Double(1.5));
        assert_eq!(parse_param_heuristic("x"), Value::Text("x".into()));
    }

    #[test]
    fn array_binary_roundtrip() {
        // PostgreSQL array_send/array_recv 布局：int4[] 与 text[]（含 NULL）。
        for (raw, kind, oid) in [
            ("{1,2,3}", ArrayKind::Int, 1007),
            ("{1,NULL,3}", ArrayKind::Int, 1007),
            ("{}", ArrayKind::Int, 1007),
            ("{9000000000}", ArrayKind::BigInt, 1016),
            ("{x,\"y z\",NULL}", ArrayKind::Text, 1009),
            ("{t,f}", ArrayKind::Boolean, 1000),
            ("{1.5,2.0}", ArrayKind::Double, 1022),
        ] {
            let value = Value::Text(raw.to_string());
            let encoded = encode_array_binary(&value, kind).unwrap();
            assert_eq!(i32::from_be_bytes(encoded[0..4].try_into().unwrap()), 1);
            assert_eq!(
                u32::from_be_bytes(encoded[8..12].try_into().unwrap()),
                kind.element_oid()
            );
            let decoded = decode_array_binary(&encoded, kind, oid).unwrap();
            assert_eq!(decoded, Value::Text(raw.to_string()), "raw={raw}");
        }
        // 多维数组明确拒绝。
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2i32.to_be_bytes());
        bytes.extend_from_slice(&0i32.to_be_bytes());
        bytes.extend_from_slice(&23u32.to_be_bytes());
        assert!(decode_array_binary(&bytes, ArrayKind::Int, 1007).is_err());
    }

    #[test]
    fn scram_verifier_accepts_correct_proof_only() {
        // 与客户端一致地派生校验子与 proof。
        let verifier = dayudb::scram_verifier_with("pencil", b"0123456789abcdef", 4096);
        let auth_message = "n=alice,r=abc,s=c2FsdA==,i=4096";
        let client_proof = |password: &str| -> Vec<u8> {
            let mut salted = [0u8; 32];
            pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &verifier.salt, 4096, &mut salted);
            let client_key = hmac_sha256(&salted, b"Client Key");
            let signature = hmac_sha256(&Sha256::digest(client_key), auth_message.as_bytes());
            client_key
                .iter()
                .zip(signature.iter())
                .map(|(a, b)| a ^ b)
                .collect()
        };
        let signature = scram_verify(
            &verifier.stored_key,
            &verifier.server_key,
            auth_message,
            &client_proof("pencil"),
        )
        .expect("correct password verifies");
        // 服务端签名可以让客户端校验服务端身份。
        assert_eq!(
            signature,
            hmac_sha256(&verifier.server_key, auth_message.as_bytes())
        );
        assert!(scram_verify(
            &verifier.stored_key,
            &verifier.server_key,
            auth_message,
            &client_proof("wrong")
        )
        .is_none());
    }

    #[test]
    fn numeric_binary_roundtrip() {
        for text in ["0", "1.23", "-42.5000", "10000", "0.00005"] {
            let encoded = encode_numeric(text).unwrap();
            assert_eq!(decode_numeric_binary(&encoded).unwrap(), text);
        }
    }

    #[test]
    fn rfc7677_scram_vector() {
        let password = b"pencil";
        let salt = base64::engine::general_purpose::STANDARD
            .decode("W22ZaJ0SNY7soEsUEjb6gQ==")
            .unwrap();
        let mut salted = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(password, &salt, 4096, &mut salted);
        let client_key = hmac_sha256(&salted, b"Client Key");
        let stored_key = Sha256::digest(client_key);
        let auth_message = "n=user,r=rOprNGfwEbeRWgbNEkqO,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096,c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
        let signature = hmac_sha256(&stored_key, auth_message.as_bytes());
        let proof: Vec<u8> = client_key
            .iter()
            .zip(signature.iter())
            .map(|(a, b)| a ^ b)
            .collect();
        assert_eq!(
            base64::engine::general_purpose::STANDARD.encode(proof),
            "dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        let server_key = hmac_sha256(&salted, b"Server Key");
        let server_signature = hmac_sha256(&server_key, auth_message.as_bytes());
        assert_eq!(
            base64::engine::general_purpose::STANDARD.encode(server_signature),
            "6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4="
        );
    }

    #[test]
    fn command_tags() {
        let select = QueryResult {
            rows: vec![vec![Value::BigInt(1)]],
            ..QueryResult::default()
        };
        assert_eq!(command_tag("SELECT 1", &select), "SELECT 1");
        let insert = QueryResult {
            affected: 2,
            ..QueryResult::default()
        };
        assert_eq!(
            command_tag("INSERT INTO t VALUES (1)", &insert),
            "INSERT 0 2"
        );
        assert_eq!(
            command_tag("CREATE TABLE t (id BIGINT)", &select),
            "CREATE TABLE"
        );
        assert_eq!(command_tag("TRUNCATE TABLE t", &insert), "TRUNCATE TABLE");
        assert_eq!(
            command_tag("ALTER TABLE t ADD COLUMN c BIGINT", &select),
            "ALTER TABLE"
        );
        assert_eq!(command_tag("NOTIFY chan, 'x'", &select), "NOTIFY");
        assert_eq!(command_tag("GRANT SELECT ON t TO alice", &select), "GRANT");
        assert_eq!(
            command_tag("CREATE ROLE alice LOGIN", &select),
            "CREATE ROLE"
        );
    }
}

use base64::Engine as _;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub user: String,
    pub password: Option<String>,
    /// 多用户认证：启动握手时按角色名查目录（`None` 为单用户模式）。
    pub roles: Option<RoleDirectory>,
}

/// 角色目录：包装 `Database` 用于握手期的角色查询。
#[derive(Clone)]
pub struct RoleDirectory {
    database: Arc<dayudb::Database>,
}

impl std::fmt::Debug for RoleDirectory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RoleDirectory")
    }
}

/// 握手需要的角色信息。
#[derive(Clone)]
pub struct RoleRecord {
    pub login: bool,
    pub verifier: Option<dayudb::ScramVerifier>,
}

impl RoleDirectory {
    #[must_use]
    pub fn new(database: Arc<dayudb::Database>) -> Self {
        Self { database }
    }

    fn lookup(&self, name: &str) -> Option<RoleRecord> {
        let role = self.database.lookup_role(name)?;
        Some(RoleRecord {
            login: role.login,
            verifier: role.password,
        })
    }
}

impl AuthConfig {
    /// 绑定角色目录：之后握手按角色口令认证。
    #[must_use]
    pub fn with_roles(mut self, database: Arc<dayudb::Database>) -> Self {
        self.roles = Some(RoleDirectory::new(database));
        self
    }
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            user: "dayudb".into(),
            password: None,
            roles: None,
        }
    }
}

/// SCRAM 认证凭据：单用户模式用明文口令，多用户模式用目录里的校验子。
enum ScramCredential<'a> {
    Password(&'a str),
    Verifier(&'a dayudb::ScramVerifier),
}

fn sasl_authenticate<S: Read + Write>(
    stream: &mut S,
    auth: &AuthConfig,
    startup_user: &str,
) -> io::Result<bool> {
    if startup_user != auth.user {
        write_error_raw(
            stream,
            "28P01",
            &format!("password authentication failed for user \"{startup_user}\""),
            None,
        )?;
        return Ok(false);
    }
    let Some(password) = &auth.password else {
        return Ok(true);
    };
    sasl_authenticate_with(stream, startup_user, ScramCredential::Password(password))
}

fn sasl_authenticate_with_verifier<S: Read + Write>(
    stream: &mut S,
    verifier: &dayudb::ScramVerifier,
    startup_user: &str,
) -> io::Result<bool> {
    sasl_authenticate_with(stream, startup_user, ScramCredential::Verifier(verifier))
}

fn sasl_authenticate_with<S: Read + Write>(
    stream: &mut S,
    startup_user: &str,
    credential: ScramCredential<'_>,
) -> io::Result<bool> {
    let engine = base64::engine::general_purpose::STANDARD;
    // 认证需要的四个量：salt、iterations、StoredKey、ServerKey。
    let (salt, iterations, stored_key, server_key): (Vec<u8>, u32, Vec<u8>, Vec<u8>) =
        match &credential {
            ScramCredential::Password(password) => {
                let mut salt = [0u8; 16];
                rand::rngs::OsRng.fill_bytes(&mut salt);
                let mut salted = [0u8; 32];
                pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, 4096, &mut salted);
                let client_key = hmac_sha256(&salted, b"Client Key");
                let stored_key = Sha256::digest(client_key).to_vec();
                let server_key = hmac_sha256(&salted, b"Server Key").to_vec();
                (salt.to_vec(), 4096, stored_key, server_key.to_vec())
            }
            ScramCredential::Verifier(verifier) => (
                verifier.salt.clone(),
                verifier.iterations,
                verifier.stored_key.clone(),
                verifier.server_key.clone(),
            ),
        };

    let mut payload = 10u32.to_be_bytes().to_vec();
    payload.extend_from_slice(b"SCRAM-SHA-256\0\0");
    write_message(stream, b'R', &payload)?;

    let Some((kind, initial)) = read_typed(stream)? else {
        return Ok(false);
    };
    if kind != b'p' {
        return Ok(false);
    }
    let mechanism_end = initial.iter().position(|byte| *byte == 0).unwrap_or(0);
    let mechanism = String::from_utf8_lossy(&initial[..mechanism_end]);
    if mechanism != "SCRAM-SHA-256" {
        write_error_raw(stream, "08P01", "unsupported SASL mechanism", None)?;
        return Ok(false);
    }
    let mut offset = mechanism_end + 1;
    let len = read_i32(&initial, &mut offset);
    if len < 0 {
        return Ok(false);
    }
    let client_first =
        String::from_utf8_lossy(&initial[offset..offset + len as usize]).into_owned();
    let Some(client_first_bare) = client_first
        .strip_prefix("n,,")
        .or_else(|| client_first.strip_prefix("y,,"))
    else {
        write_error_raw(
            stream,
            "08P01",
            "malformed SCRAM client-first-message",
            None,
        )?;
        return Ok(false);
    };
    let client_nonce = attribute(client_first_bare, "r").unwrap_or_default();
    if client_nonce.is_empty() {
        write_error_raw(stream, "08P01", "missing SCRAM nonce", None)?;
        return Ok(false);
    }

    let mut nonce_bytes = [0u8; 18];
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
    let salt_b64 = engine.encode(&salt);
    let server_nonce = engine.encode(nonce_bytes);
    let combined_nonce = format!("{client_nonce}{server_nonce}");
    let server_first = format!("r={combined_nonce},s={salt_b64},i={iterations}");
    let mut continue_payload = 11u32.to_be_bytes().to_vec();
    continue_payload.extend_from_slice(server_first.as_bytes());
    write_message(stream, b'R', &continue_payload)?;

    let Some((kind, final_message)) = read_typed(stream)? else {
        return Ok(false);
    };
    if kind != b'p' {
        return Ok(false);
    }
    let client_final = String::from_utf8_lossy(&final_message).into_owned();
    let Some(without_proof) = client_final.split_once(",p=").map(|(head, _)| head) else {
        write_error_raw(
            stream,
            "08P01",
            "malformed SCRAM client-final-message",
            None,
        )?;
        return Ok(false);
    };
    if attribute(&client_final, "r").as_deref() != Some(combined_nonce.as_str()) {
        write_error_raw(stream, "28P01", "SCRAM nonce mismatch", None)?;
        return Ok(false);
    }
    let proof = attribute(&client_final, "p").unwrap_or_default();

    let auth_message = format!("{client_first_bare},{server_first},{without_proof}");
    let Ok(proof) = engine.decode(proof.as_bytes()) else {
        write_error_raw(stream, "28P01", "invalid SCRAM proof", None)?;
        return Ok(false);
    };
    let Some(server_signature) = scram_verify(&stored_key, &server_key, &auth_message, &proof)
    else {
        write_error_raw(
            stream,
            "28P01",
            &format!("password authentication failed for user \"{startup_user}\""),
            None,
        )?;
        return Ok(false);
    };

    let mut final_payload = 12u32.to_be_bytes().to_vec();
    final_payload.extend_from_slice(format!("v={}", engine.encode(server_signature)).as_bytes());
    write_message(stream, b'R', &final_payload)?;
    Ok(true)
}

/// 验证 SCRAM client proof：`ClientKey = proof XOR ClientSignature`，
/// 要求 `SHA256(ClientKey) == StoredKey`；成功时返回 `ServerSignature`。
fn scram_verify(
    stored_key: &[u8],
    server_key: &[u8],
    auth_message: &str,
    proof: &[u8],
) -> Option<[u8; 32]> {
    let client_signature = hmac_sha256(stored_key, auth_message.as_bytes());
    if proof.len() != client_signature.len() {
        return None;
    }
    let recovered: Vec<u8> = proof
        .iter()
        .zip(client_signature.iter())
        .map(|(a, b)| a ^ b)
        .collect();
    if !constant_time_eq(Sha256::digest(&recovered).as_slice(), stored_key) {
        return None;
    }
    Some(hmac_sha256(server_key, auth_message.as_bytes()))
}

fn attribute(message: &str, key: &str) -> Option<String> {
    message.split(',').find_map(|part| {
        part.strip_prefix(&format!("{key}="))
            .map(ToString::to_string)
    })
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}
