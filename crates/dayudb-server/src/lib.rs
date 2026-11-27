//! dayudb 的 pgwire v3 协议核心（M4 基础版）。

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use dayudb::{
    parse_bytea, parse_date, parse_interval, parse_numeric, parse_time, parse_timestamp,
    ColumnInfo, ColumnType, Database, QueryResult, Session, Value,
};

const MAX_MESSAGE: usize = 16 * 1024 * 1024;

static BACKEND_SECRET: AtomicU32 = AtomicU32::new(1);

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
    described: bool,
    execution: Option<PortalExecution>,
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

pub fn serve_connection(mut stream: TcpStream, database: Arc<Database>) -> io::Result<()> {
    let mut session = database.connect();
    let mut statements: HashMap<String, PreparedStatement> = HashMap::new();
    let mut portals: HashMap<String, Portal> = HashMap::new();
    let mut extended_error = false;

    loop {
        let Some((kind, payload)) = read_typed(&mut stream)? else {
            return Ok(());
        };

        // PostgreSQL 在扩展查询周期内出错后，会忽略除 Sync 之外的消息。
        if extended_error {
            match kind {
                b'S' => {
                    extended_error = false;
                    write_ready(&mut stream, session.transaction_status())?;
                }
                b'X' => return Ok(()),
                _ => {}
            }
            continue;
        }

        match kind {
            b'Q' => {
                let sql = cstring(&payload, 0);
                let batch = split_sql(&sql);
                if batch.is_empty() {
                    write_message(&mut stream, b'I', &[])?;
                } else {
                    for statement in batch {
                        match session.execute(&statement, &[]) {
                            Ok(result) => {
                                write_result(&mut stream, &statement, &result, &[], true)?
                            }
                            Err(error) => {
                                write_error(
                                    &mut stream,
                                    error.sqlstate(),
                                    &error.to_string(),
                                    error.position(),
                                )?;
                                break;
                            }
                        }
                    }
                }
                write_ready(&mut stream, session.transaction_status())?;
            }
            b'P' => match parse_parse_message(&payload) {
                Ok((name, sql, param_oids)) => {
                    if !name.is_empty() && statements.contains_key(&name) {
                        let error = ProtocolError::new(
                            "42P05",
                            format!("prepared statement \"{name}\" already exists"),
                        );
                        fail(&mut stream, &mut extended_error, &error)?;
                    } else {
                        statements.insert(name, PreparedStatement { sql, param_oids });
                        write_message(&mut stream, b'1', &[])?;
                    }
                }
                Err(error) => fail(&mut stream, &mut extended_error, &error)?,
            },
            b'B' => match parse_bind_message(&payload, &statements) {
                Ok((name, portal)) => {
                    if !name.is_empty() && portals.contains_key(&name) {
                        let error = ProtocolError::new(
                            "42P03",
                            format!("portal \"{name}\" already exists"),
                        );
                        fail(&mut stream, &mut extended_error, &error)?;
                    } else {
                        portals.insert(name, portal);
                        write_message(&mut stream, b'2', &[])?;
                    }
                }
                Err(error) => fail(&mut stream, &mut extended_error, &error)?,
            },
            b'D' => match describe_message(&payload) {
                Ok((target, name)) => {
                    if target == b'S' {
                        let Some(statement) = statements.get(&name) else {
                            let error =
                                ProtocolError::new("26000", "prepared statement does not exist");
                            fail(&mut stream, &mut extended_error, &error)?;
                            continue;
                        };
                        write_parameter_description(&mut stream, &statement.param_oids)?;
                        let params: Vec<Value> = statement
                            .param_oids
                            .iter()
                            .map(|oid| describe_value(*oid))
                            .collect();
                        match session.describe(&statement.sql, &params) {
                            Ok(Some(columns)) => {
                                write_row_description(&mut stream, &columns, &[])?;
                            }
                            Ok(None) => write_message(&mut stream, b'n', &[])?,
                            Err(error) => fail_sql(&mut stream, &mut extended_error, error)?,
                        }
                    } else if target == b'P' {
                        let Some(portal) = portals.get_mut(&name) else {
                            let error = ProtocolError::new("26000", "portal does not exist");
                            fail(&mut stream, &mut extended_error, &error)?;
                            continue;
                        };
                        let Some(statement) = statements.get(&portal.statement) else {
                            let error =
                                ProtocolError::new("26000", "prepared statement does not exist");
                            fail(&mut stream, &mut extended_error, &error)?;
                            continue;
                        };
                        match session.describe(&statement.sql, &portal.params) {
                            Ok(Some(columns)) => {
                                if let Err(error) =
                                    validate_result_formats(&portal.result_formats, columns.len())
                                {
                                    fail(&mut stream, &mut extended_error, &error)?;
                                } else {
                                    write_row_description(
                                        &mut stream,
                                        &columns,
                                        &portal.result_formats,
                                    )?;
                                    portal.described = true;
                                }
                            }
                            Ok(None) => {
                                write_message(&mut stream, b'n', &[])?;
                                portal.described = true;
                            }
                            Err(error) => fail_sql(&mut stream, &mut extended_error, error)?,
                        }
                    } else {
                        let error = ProtocolError::new("08P01", "invalid Describe target");
                        fail(&mut stream, &mut extended_error, &error)?;
                    }
                }
                Err(error) => fail(&mut stream, &mut extended_error, &error)?,
            },
            b'E' => match execute_message(&payload) {
                Ok((name, max_rows)) if max_rows >= 0 => {
                    let Some(portal) = portals.get_mut(&name) else {
                        let error = ProtocolError::new("26000", "portal does not exist");
                        fail(&mut stream, &mut extended_error, &error)?;
                        continue;
                    };
                    let Some(statement) = statements.get(&portal.statement) else {
                        let error =
                            ProtocolError::new("26000", "prepared statement does not exist");
                        fail(&mut stream, &mut extended_error, &error)?;
                        continue;
                    };
                    execute_portal(
                        &mut stream,
                        &mut session,
                        statement,
                        portal,
                        max_rows as usize,
                        &mut extended_error,
                    )?;
                }
                Ok((_, _)) => {
                    let error = ProtocolError::new("08P01", "negative max_rows");
                    fail(&mut stream, &mut extended_error, &error)?;
                }
                Err(error) => fail(&mut stream, &mut extended_error, &error)?,
            },
            b'S' => {
                extended_error = false;
                write_ready(&mut stream, session.transaction_status())?;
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
                            fail(&mut stream, &mut extended_error, &error)?;
                            continue;
                        }
                    }
                    write_message(&mut stream, b'3', &[])?;
                }
                Err(error) => fail(&mut stream, &mut extended_error, &error)?,
            },
            b'H' => {}
            b'X' => return Ok(()),
            _ => {
                let error = ProtocolError::new("08P01", "unsupported protocol message");
                fail(&mut stream, &mut extended_error, &error)?;
            }
        }
    }
}

fn fail(
    stream: &mut TcpStream,
    extended_error: &mut bool,
    error: &ProtocolError,
) -> io::Result<()> {
    write_error(stream, &error.sqlstate, &error.message, None)?;
    *extended_error = true;
    Ok(())
}

fn fail_sql(
    stream: &mut TcpStream,
    extended_error: &mut bool,
    error: dayudb::Error,
) -> io::Result<()> {
    write_error(
        stream,
        error.sqlstate(),
        &error.to_string(),
        error.position(),
    )?;
    *extended_error = true;
    Ok(())
}

fn execute_portal(
    stream: &mut TcpStream,
    session: &mut Session,
    statement: &PreparedStatement,
    portal: &mut Portal,
    max_rows: usize,
    extended_error: &mut bool,
) -> io::Result<()> {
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
            Err(error) => return fail_sql(stream, extended_error, error),
        }
    }

    let execution = portal.execution.as_mut().expect("execution was set");
    let columns = &execution.result.columns;
    if let Err(error) = validate_result_formats(&portal.result_formats, columns.len()) {
        return fail(stream, extended_error, &error);
    }

    if !portal.described && !columns.is_empty() {
        write_row_description(stream, columns, &portal.result_formats)?;
        portal.described = true;
    }

    let total = execution.result.rows.len();
    let end = if max_rows == 0 {
        total
    } else {
        execution.position.saturating_add(max_rows).min(total)
    };
    for row in &execution.result.rows[execution.position..end] {
        write_data_row(stream, row, columns, &portal.result_formats)?;
    }
    execution.position = end;

    if end < total {
        write_message(stream, b's', &[])?;
    } else {
        write_command_complete(stream, &execution.tag)?;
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

    if param_oids.is_empty() {
        param_oids = vec![25; max_parameter(&sql)];
    } else {
        let max = max_parameter(&sql);
        if max > param_oids.len() {
            param_oids.resize(max, 25);
        }
        for oid in &mut param_oids {
            if *oid == 0 {
                *oid = 25;
            }
        }
    }
    Ok((name, sql, param_oids))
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
            described: false,
            execution: None,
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
        16 if bytes.len() == 1 => Ok(Value::Boolean(bytes[0] != 0)),
        17 => Ok(Value::Bytea(bytes.to_vec())),
        20 if bytes.len() == 8 => Ok(Value::BigInt(i64::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))),
        21 if bytes.len() == 2 => Ok(Value::BigInt(i16::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ) as i64)),
        23 if bytes.len() == 4 => Ok(Value::BigInt(i32::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ) as i64)),
        18 | 19 | 25 | 1043 => std::str::from_utf8(bytes)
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

fn read_typed(stream: &mut TcpStream) -> io::Result<Option<(u8, Vec<u8>)>> {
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

fn write_message(stream: &mut TcpStream, kind: u8, payload: &[u8]) -> io::Result<()> {
    stream.write_all(&[kind])?;
    stream.write_all(&((payload.len() + 4) as u32).to_be_bytes())?;
    stream.write_all(payload)
}

fn write_ready(stream: &mut TcpStream, status: u8) -> io::Result<()> {
    write_message(stream, b'Z', &[status])
}

fn write_error(
    stream: &mut TcpStream,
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

fn write_result(
    stream: &mut TcpStream,
    sql: &str,
    result: &QueryResult,
    formats: &[i16],
    send_row_description: bool,
) -> io::Result<()> {
    if send_row_description && !result.columns.is_empty() {
        write_row_description(stream, &result.columns, formats)?;
    }
    for row in &result.rows {
        write_data_row(stream, row, &result.columns, formats)?;
    }
    write_command_complete(stream, &command_tag(sql, result))
}

fn write_command_complete(stream: &mut TcpStream, tag: &str) -> io::Result<()> {
    let mut payload = tag.as_bytes().to_vec();
    payload.push(0);
    write_message(stream, b'C', &payload)
}

fn write_row_description(
    stream: &mut TcpStream,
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
        payload.extend_from_slice(&type_oid(column.ty).to_be_bytes());
        payload.extend_from_slice(&type_size(column.ty).to_be_bytes());
        payload.extend_from_slice(&type_modifier(column.ty).to_be_bytes());
        payload.extend_from_slice(&format_code(formats, index).to_be_bytes());
    }
    write_message(stream, b'T', &payload)
}

fn write_data_row(
    stream: &mut TcpStream,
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
            encode_binary(value, columns[index].ty)?
        } else {
            value.format().into_bytes()
        };
        payload.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
        payload.extend_from_slice(&bytes);
    }
    write_message(stream, b'D', &payload)
}

fn write_parameter_description(stream: &mut TcpStream, oids: &[u32]) -> io::Result<()> {
    let mut payload = (oids.len() as u16).to_be_bytes().to_vec();
    for oid in oids {
        payload.extend_from_slice(&oid.to_be_bytes());
    }
    write_message(stream, b't', &payload)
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
    }
}

fn type_size(ty: ColumnType) -> i16 {
    match ty {
        ColumnType::BigInt | ColumnType::Double => 8,
        ColumnType::Numeric { .. } | ColumnType::Text | ColumnType::Bytea => -1,
        ColumnType::Boolean => 1,
        ColumnType::Date => 4,
        ColumnType::Time | ColumnType::Timestamp | ColumnType::TimestampTz => 8,
        ColumnType::Interval => 16,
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
        "ANALYZE" => "ANALYZE".into(),
        "EXPLAIN" => "EXPLAIN".into(),
        _ => "OK".into(),
    }
}

fn encode_binary(value: &Value, ty: ColumnType) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    match ty {
        ColumnType::BigInt => {
            let number = match value {
                Value::BigInt(number) => *number,
                other => parse_i64(&other.format()),
            };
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
        ColumnType::Text => bytes.extend_from_slice(value.format().as_bytes()),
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

pub fn handshake(stream: &mut TcpStream, auth: &AuthConfig) -> io::Result<bool> {
    loop {
        let mut length = [0u8; 4];
        if stream.read_exact(&mut length).is_err() {
            return Ok(false);
        }
        let length = u32::from_be_bytes(length) as usize;
        if !(8..=MAX_MESSAGE).contains(&length) {
            return Ok(false);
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
            80877102 => return Ok(false), // CancelRequest
            196608 => {
                let params = startup_parameters(&payload[4..]);
                let user = params.get("user").cloned().unwrap_or_default();
                if auth.password.is_some() && !sasl_authenticate(stream, auth, &user)? {
                    return Ok(false);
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
                write_ready(stream, b'I')?;
                return Ok(true);
            }
            _ => {
                write_error(stream, "08P01", "unsupported protocol version", None)?;
                return Ok(false);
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
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            user: "dayudb".into(),
            password: None,
        }
    }
}

fn sasl_authenticate(
    stream: &mut TcpStream,
    auth: &AuthConfig,
    startup_user: &str,
) -> io::Result<bool> {
    if startup_user != auth.user {
        write_error(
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
        write_error(stream, "08P01", "unsupported SASL mechanism", None)?;
        return Ok(false);
    }
    let mut offset = mechanism_end + 1;
    let len = read_i32(&initial, &mut offset);
    if len < 0 {
        return Ok(false);
    }
    let client_first =
        String::from_utf8_lossy(&initial[offset..offset + len as usize]).into_owned();
    let Some(client_first_bare) = client_first.strip_prefix("n,,") else {
        write_error(
            stream,
            "08P01",
            "malformed SCRAM client-first-message",
            None,
        )?;
        return Ok(false);
    };
    let client_nonce = attribute(client_first_bare, "r").unwrap_or_default();
    if client_nonce.is_empty() {
        write_error(stream, "08P01", "missing SCRAM nonce", None)?;
        return Ok(false);
    }

    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 18];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
    let salt_b64 = base64::engine::general_purpose::STANDARD.encode(salt);
    let server_nonce = base64::engine::general_purpose::STANDARD.encode(nonce_bytes);
    let combined_nonce = format!("{client_nonce}{server_nonce}");
    let server_first = format!("r={combined_nonce},s={salt_b64},i=4096");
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
        write_error(
            stream,
            "08P01",
            "malformed SCRAM client-final-message",
            None,
        )?;
        return Ok(false);
    };
    if attribute(&client_final, "r").as_deref() != Some(combined_nonce.as_str()) {
        write_error(stream, "28P01", "SCRAM nonce mismatch", None)?;
        return Ok(false);
    }
    let proof = attribute(&client_final, "p").unwrap_or_default();

    let mut salted = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, 4096, &mut salted);
    let client_key = hmac_sha256(&salted, b"Client Key");
    let stored_key = Sha256::digest(client_key);
    let auth_message = format!("{client_first_bare},{server_first},{without_proof}");
    let client_signature = hmac_sha256(&stored_key, auth_message.as_bytes());
    let expected: Vec<u8> = client_key
        .iter()
        .zip(client_signature.iter())
        .map(|(a, b)| a ^ b)
        .collect();
    let Ok(proof) = base64::engine::general_purpose::STANDARD.decode(proof.as_bytes()) else {
        write_error(stream, "28P01", "invalid SCRAM proof", None)?;
        return Ok(false);
    };
    if !constant_time_eq(&proof, &expected) {
        write_error(
            stream,
            "28P01",
            &format!("password authentication failed for user \"{startup_user}\""),
            None,
        )?;
        return Ok(false);
    }

    let server_key = hmac_sha256(&salted, b"Server Key");
    let server_signature = hmac_sha256(&server_key, auth_message.as_bytes());
    let mut final_payload = 12u32.to_be_bytes().to_vec();
    final_payload.extend_from_slice(
        format!(
            "v={}",
            base64::engine::general_purpose::STANDARD.encode(server_signature)
        )
        .as_bytes(),
    );
    write_message(stream, b'R', &final_payload)?;
    Ok(true)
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
