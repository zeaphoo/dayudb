//! dayudb 的 pgwire v3 协议核心（M4 基础版）。

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use dayudb::{ColumnType, Database, QueryResult, Value};

const MAX_MESSAGE: usize = 16 * 1024 * 1024;

pub fn serve_connection(mut stream: TcpStream, database: Arc<Database>) -> io::Result<()> {
    let mut session = database.connect();
    let mut statements: HashMap<String, String> = HashMap::new();
    let mut portals: HashMap<String, (String, Vec<Option<String>>)> = HashMap::new();

    loop {
        let Some((kind, payload)) = read_typed(&mut stream)? else {
            return Ok(());
        };
        match kind {
            b'Q' => {
                let sql = cstring(&payload, 0);
                for statement in split_sql(&sql) {
                    match session.execute(&statement, &[]) {
                        Ok(result) => write_result(&mut stream, &statement, &result)?,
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
                write_ready(&mut stream, session.transaction_status())?;
            }
            b'P' => {
                let mut offset = 0;
                let name = cstring(&payload, offset);
                offset += name.len() + 1;
                let sql = cstring(&payload, offset);
                statements.insert(name, sql);
            }
            b'B' => {
                let mut offset = 0;
                let portal = cstring(&payload, offset);
                offset += portal.len() + 1;
                let statement = cstring(&payload, offset);
                offset += statement.len() + 1;
                let format_count = read_u16(&payload, &mut offset);
                offset += format_count as usize * 2;
                let param_count = read_u16(&payload, &mut offset);
                let mut params = Vec::with_capacity(param_count as usize);
                for _ in 0..param_count {
                    let len = read_i32(&payload, &mut offset);
                    if len < 0 {
                        params.push(None);
                    } else {
                        let start = offset;
                        offset += len as usize;
                        params.push(Some(
                            String::from_utf8_lossy(&payload[start..offset]).into_owned(),
                        ));
                    }
                }
                portals.insert(portal, (statement, params));
            }
            b'D' => {
                let target = payload.first().copied().unwrap_or(b'S');
                let name = if payload.len() > 1 {
                    cstring(&payload, 1)
                } else {
                    String::new()
                };
                let _ = name;
                let _ = target;
                write_message(&mut stream, b't', &0u16.to_be_bytes())?;
                write_message(&mut stream, b'n', &[])?;
            }
            b'E' => {
                let portal = cstring(&payload, 0);
                let Some((statement, params)) = portals.get(&portal).cloned() else {
                    write_error(&mut stream, "26000", "portal does not exist", None)?;
                    continue;
                };
                let Some(sql) = statements.get(&statement).cloned() else {
                    write_error(
                        &mut stream,
                        "26000",
                        "prepared statement does not exist",
                        None,
                    )?;
                    continue;
                };
                let values: Vec<Value> = params
                    .into_iter()
                    .map(|param| match param {
                        None => Value::Null,
                        Some(text) => parse_param(&text),
                    })
                    .collect();
                match session.execute(&sql, &values) {
                    Ok(result) => write_result(&mut stream, &sql, &result)?,
                    Err(error) => write_error(
                        &mut stream,
                        error.sqlstate(),
                        &error.to_string(),
                        error.position(),
                    )?,
                }
            }
            b'S' => write_ready(&mut stream, session.transaction_status())?,
            b'C' => {
                if payload.len() >= 2 {
                    let target = payload[0];
                    let name = cstring(&payload, 1);
                    if target == b'S' {
                        statements.remove(&name);
                    } else {
                        portals.remove(&name);
                    }
                }
            }
            b'H' => {}
            b'X' => return Ok(()),
            _ => {
                write_error(&mut stream, "08P01", "unsupported protocol message", None)?;
            }
        }
    }
}

fn startup_user(payload: &[u8]) -> Option<String> {
    let mut offset = 0;
    while offset < payload.len() {
        let key = cstring(payload, offset);
        offset += key.len() + 1;
        if key.is_empty() {
            break;
        }
        let value = cstring(payload, offset);
        offset += value.len() + 1;
        if key == "user" {
            return Some(value);
        }
    }
    None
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

fn write_result(stream: &mut TcpStream, sql: &str, result: &QueryResult) -> io::Result<()> {
    if !result.columns.is_empty() {
        write_row_description(stream, &result.columns)?;
        for row in &result.rows {
            let mut payload = Vec::new();
            payload.extend_from_slice(&(row.len() as u16).to_be_bytes());
            for value in row {
                match value {
                    Value::Null => payload.extend_from_slice(&(-1i32).to_be_bytes()),
                    other => {
                        let text = other.format();
                        payload.extend_from_slice(&(text.len() as i32).to_be_bytes());
                        payload.extend_from_slice(text.as_bytes());
                    }
                }
            }
            write_message(stream, b'D', &payload)?;
        }
    }
    let tag = command_tag(sql, result);
    let mut payload = tag.into_bytes();
    payload.push(0);
    write_message(stream, b'C', &payload)
}

fn write_row_description(stream: &mut TcpStream, columns: &[dayudb::ColumnInfo]) -> io::Result<()> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&(columns.len() as u16).to_be_bytes());
    for column in columns {
        payload.extend_from_slice(column.name.as_bytes());
        payload.push(0);
        payload.extend_from_slice(&0u32.to_be_bytes());
        payload.extend_from_slice(&0i16.to_be_bytes());
        payload.extend_from_slice(&type_oid(column.ty).to_be_bytes());
        payload.extend_from_slice(&(-1i16).to_be_bytes());
        payload.extend_from_slice(&(-1i32).to_be_bytes());
        payload.extend_from_slice(&0i16.to_be_bytes());
    }
    write_message(stream, b'T', &payload)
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

fn command_tag(sql: &str, result: &QueryResult) -> String {
    let keyword = sql
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    match keyword.as_str() {
        "SELECT" => format!("SELECT {}", result.rows.len()),
        "INSERT" => format!("INSERT 0 {}", result.affected),
        "UPDATE" => format!("UPDATE {}", result.affected),
        "DELETE" => format!("DELETE {}", result.affected),
        "CREATE" => "CREATE".into(),
        "DROP" => "DROP".into(),
        "BEGIN" | "START" => "BEGIN".into(),
        "COMMIT" => "COMMIT".into(),
        "ROLLBACK" => "ROLLBACK".into(),
        "SAVEPOINT" => "SAVEPOINT".into(),
        "SET" => "SET".into(),
        "ANALYZE" => "ANALYZE".into(),
        "EXPLAIN" => "EXPLAIN".into(),
        _ => "OK".into(),
    }
}

fn cstring(payload: &[u8], offset: usize) -> String {
    let end = payload[offset..]
        .iter()
        .position(|byte| *byte == 0)
        .map_or(payload.len(), |position| offset + position);
    String::from_utf8_lossy(&payload[offset..end]).into_owned()
}

fn read_u16(payload: &[u8], offset: &mut usize) -> u16 {
    let value = u16::from_be_bytes([payload[*offset], payload[*offset + 1]]);
    *offset += 2;
    value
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

fn parse_param(text: &str) -> Value {
    if let Ok(value) = text.parse::<i64>() {
        return Value::BigInt(value);
    }
    if let Ok(value) = text.parse::<f64>() {
        return Value::Double(value);
    }
    Value::Text(text.to_string())
}

fn split_sql(sql: &str) -> Vec<String> {
    sql.split(';')
        .map(str::trim)
        .filter(|statement| !statement.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// 处理启动消息；返回是否进入正常查询循环。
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
                let user = startup_user(&payload[4..]).unwrap_or_default();
                if auth.password.is_some() && !sasl_authenticate(stream, auth, &user)? {
                    return Ok(false);
                }
                write_message(stream, b'R', &0u32.to_be_bytes())?;
                for (key, value) in [
                    ("server_version", "16.0"),
                    ("client_encoding", "UTF8"),
                    ("DateStyle", "ISO"),
                ] {
                    let mut status = Vec::new();
                    status.extend_from_slice(key.as_bytes());
                    status.push(0);
                    status.extend_from_slice(value.as_bytes());
                    status.push(0);
                    write_message(stream, b'S', &status)?;
                }
                let mut backend = Vec::new();
                backend.extend_from_slice(&std::process::id().to_be_bytes());
                backend.extend_from_slice(&0u32.to_be_bytes());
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
    fn parses_parameters() {
        assert_eq!(parse_param("42"), Value::BigInt(42));
        assert_eq!(parse_param("1.5"), Value::Double(1.5));
        assert_eq!(parse_param("x"), Value::Text("x".into()));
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
