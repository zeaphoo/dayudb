use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

use dayudb::Database;

fn start_server() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let database = Arc::new(Database::open(dir.path()).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = dayudb_server::handshake(&mut stream, &dayudb_server::AuthConfig::default());
            let _ = dayudb_server::serve_connection(stream, database);
        }
    });
    (dir, address)
}

fn read_message(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut kind = [0u8; 1];
    stream.read_exact(&mut kind).unwrap();
    let mut length = [0u8; 4];
    stream.read_exact(&mut length).unwrap();
    let length = u32::from_be_bytes(length) as usize - 4;
    let mut payload = vec![0u8; length];
    stream.read_exact(&mut payload).unwrap();
    (kind[0], payload)
}

fn startup(stream: &mut TcpStream) {
    let mut payload = Vec::new();
    payload.extend_from_slice(&196608u32.to_be_bytes());
    payload.extend_from_slice(b"user\0test\0\0");
    stream
        .write_all(&((payload.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&payload).unwrap();
    loop {
        let (kind, _) = read_message(stream);
        if kind == b'Z' {
            break;
        }
    }
}

#[test]
fn simple_query_roundtrip() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    let mut query = Vec::new();
    query.extend_from_slice(b"SELECT 1\0");
    stream.write_all(b"Q").unwrap();
    stream
        .write_all(&((query.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&query).unwrap();

    let mut kinds = Vec::new();
    let mut saw_data = false;
    loop {
        let (kind, payload) = read_message(&mut stream);
        kinds.push(kind);
        if kind == b'D' {
            saw_data = true;
            assert!(payload.windows(1).any(|window| window == b"1"));
        }
        if kind == b'Z' {
            break;
        }
    }
    assert!(saw_data);
    assert!(kinds.contains(&b'T'));
    assert!(kinds.contains(&b'C'));
}

#[test]
fn ssl_request_is_refused_then_startup() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    let mut ssl = Vec::new();
    ssl.extend_from_slice(&80877103u32.to_be_bytes());
    stream
        .write_all(&((ssl.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&ssl).unwrap();
    let mut answer = [0u8; 1];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"N");
    startup(&mut stream);
}

#[test]
fn extended_query_bind_and_execute() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    // Parse
    let mut parse = Vec::new();
    parse.push(0); // unnamed statement
    parse.extend_from_slice(b"SELECT $1\0");
    parse.extend_from_slice(&0u16.to_be_bytes());
    stream.write_all(b"P").unwrap();
    stream
        .write_all(&((parse.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&parse).unwrap();

    // Bind portal with one text parameter
    let mut bind = Vec::new();
    bind.push(0); // portal
    bind.push(0); // statement
    bind.extend_from_slice(&0u16.to_be_bytes());
    bind.extend_from_slice(&1u16.to_be_bytes());
    bind.extend_from_slice(&2i32.to_be_bytes());
    bind.extend_from_slice(b"42");
    bind.extend_from_slice(&0u16.to_be_bytes());
    stream.write_all(b"B").unwrap();
    stream
        .write_all(&((bind.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&bind).unwrap();

    // Execute + Sync
    let mut execute = Vec::new();
    execute.push(0);
    execute.extend_from_slice(&0u32.to_be_bytes());
    stream.write_all(b"E").unwrap();
    stream
        .write_all(&((execute.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&execute).unwrap();
    stream.write_all(b"S").unwrap();
    stream.write_all(&4u32.to_be_bytes()).unwrap();

    let mut saw_42 = false;
    loop {
        let (kind, payload) = read_message(&mut stream);
        if kind == b'D' {
            saw_42 = payload.windows(2).any(|window| window == b"42");
        }
        if kind == b'Z' {
            break;
        }
    }
    assert!(saw_42);
}

#[test]
fn four_connections_concurrent_inserts() {
    let dir = tempfile::tempdir().unwrap();
    let database = Arc::new(Database::open(dir.path()).unwrap());
    {
        let mut session = database.connect();
        session
            .execute("CREATE TABLE c (id BIGINT PRIMARY KEY)", &[])
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server_db = Arc::clone(&database);
    thread::spawn(move || {
        for _ in 0..4 {
            if let Ok((mut stream, _)) = listener.accept() {
                let db = Arc::clone(&server_db);
                thread::spawn(move || {
                    let _ = dayudb_server::handshake(
                        &mut stream,
                        &dayudb_server::AuthConfig::default(),
                    );
                    let _ = dayudb_server::serve_connection(stream, db);
                });
            }
        }
    });

    let mut handles = Vec::new();
    for client in 0..4 {
        let address = address.clone();
        handles.push(thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            startup(&mut stream);
            for row in 0..50 {
                let id = client * 50 + row;
                let sql = format!("INSERT INTO c VALUES ({id})");
                let mut payload = sql.into_bytes();
                payload.push(0);
                stream.write_all(b"Q").unwrap();
                stream
                    .write_all(&((payload.len() + 4) as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&payload).unwrap();
                loop {
                    let (kind, _) = read_message(&mut stream);
                    assert_ne!(kind, b'E');
                    if kind == b'Z' {
                        break;
                    }
                }
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let mut session = database.connect();
    let result = session.execute("SELECT id FROM c", &[]).unwrap();
    assert_eq!(result.rows.len(), 200);
}

fn send(stream: &mut TcpStream, kind: u8, payload: &[u8]) {
    stream.write_all(&[kind]).unwrap();
    stream
        .write_all(&((payload.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(payload).unwrap();
}

fn send_query(stream: &mut TcpStream, sql: &str) {
    let mut payload = sql.as_bytes().to_vec();
    payload.push(0);
    send(stream, b'Q', &payload);
}

fn send_parse(stream: &mut TcpStream, name: &str, sql: &str, oids: &[u32]) {
    let mut payload = Vec::new();
    payload.extend_from_slice(name.as_bytes());
    payload.push(0);
    payload.extend_from_slice(sql.as_bytes());
    payload.push(0);
    payload.extend_from_slice(&(oids.len() as u16).to_be_bytes());
    for oid in oids {
        payload.extend_from_slice(&oid.to_be_bytes());
    }
    send(stream, b'P', &payload);
}

fn send_bind(
    stream: &mut TcpStream,
    portal: &str,
    statement: &str,
    param_formats: &[i16],
    params: &[Option<&[u8]>],
    result_formats: &[i16],
) {
    let mut payload = Vec::new();
    payload.extend_from_slice(portal.as_bytes());
    payload.push(0);
    payload.extend_from_slice(statement.as_bytes());
    payload.push(0);
    payload.extend_from_slice(&(param_formats.len() as u16).to_be_bytes());
    for format in param_formats {
        payload.extend_from_slice(&format.to_be_bytes());
    }
    payload.extend_from_slice(&(params.len() as u16).to_be_bytes());
    for param in params {
        match param {
            None => payload.extend_from_slice(&(-1i32).to_be_bytes()),
            Some(bytes) => {
                payload.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
                payload.extend_from_slice(bytes);
            }
        }
    }
    payload.extend_from_slice(&(result_formats.len() as u16).to_be_bytes());
    for format in result_formats {
        payload.extend_from_slice(&format.to_be_bytes());
    }
    send(stream, b'B', &payload);
}

fn send_execute(stream: &mut TcpStream, portal: &str, max_rows: i32) {
    let mut payload = Vec::new();
    payload.extend_from_slice(portal.as_bytes());
    payload.push(0);
    payload.extend_from_slice(&max_rows.to_be_bytes());
    send(stream, b'E', &payload);
}

fn send_describe(stream: &mut TcpStream, target: u8, name: &str) {
    let mut payload = vec![target];
    payload.extend_from_slice(name.as_bytes());
    payload.push(0);
    send(stream, b'D', &payload);
}

fn send_close(stream: &mut TcpStream, target: u8, name: &str) {
    let mut payload = vec![target];
    payload.extend_from_slice(name.as_bytes());
    payload.push(0);
    send(stream, b'C', &payload);
}

fn send_sync(stream: &mut TcpStream) {
    send(stream, b'S', &[]);
}

fn read_until_ready(stream: &mut TcpStream) -> Vec<(u8, Vec<u8>)> {
    let mut messages = Vec::new();
    loop {
        let message = read_message(stream);
        let done = message.0 == b'Z';
        messages.push(message);
        if done {
            break;
        }
    }
    messages
}

fn expect_kind(stream: &mut TcpStream, expected: u8) -> Vec<u8> {
    let (kind, payload) = read_message(stream);
    assert_eq!(
        kind, expected,
        "expected message {}, got {}",
        expected as char, kind as char
    );
    payload
}

#[test]
fn extended_query_sends_completion_and_describe_messages() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_parse(&mut stream, "", "SELECT $1", &[]);
    expect_kind(&mut stream, b'1');

    send_bind(&mut stream, "", "", &[], &[Some(b"42")], &[]);
    expect_kind(&mut stream, b'2');

    send_describe(&mut stream, b'S', "");
    let params = expect_kind(&mut stream, b't');
    assert_eq!(u16::from_be_bytes([params[0], params[1]]), 1);
    assert_eq!(u32::from_be_bytes(params[2..6].try_into().unwrap()), 25);
    expect_kind(&mut stream, b'T');

    send_describe(&mut stream, b'P', "");
    let row_description = expect_kind(&mut stream, b'T');
    assert_eq!(
        u16::from_be_bytes([row_description[0], row_description[1]]),
        1
    );

    send_execute(&mut stream, "", 0);
    let data = expect_kind(&mut stream, b'D');
    assert!(data.windows(2).any(|window| window == b"42"));
    expect_kind(&mut stream, b'C');

    send_close(&mut stream, b'S', "");
    expect_kind(&mut stream, b'3');
    send_close(&mut stream, b'P', "");
    expect_kind(&mut stream, b'3');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
}

#[test]
fn simple_query_splits_lexically_and_reports_empty_query() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "SELECT 'a;b'");
    let messages = read_until_ready(&mut stream);
    assert!(messages.iter().any(|(kind, _)| *kind == b'T'));
    assert!(messages
        .iter()
        .any(|(kind, payload)| *kind == b'D' && payload.windows(3).any(|w| w == b"a;b")));
    assert!(messages.iter().any(|(kind, _)| *kind == b'C'));

    send_query(&mut stream, " ; -- only a comment\n");
    let messages = read_until_ready(&mut stream);
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].0, b'I');
    assert_eq!(messages[1].0, b'Z');
}

#[test]
fn extended_error_is_ignored_until_sync() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_bind(&mut stream, "p", "missing", &[], &[], &[]);
    expect_kind(&mut stream, b'E');

    // 错误后、Sync 前的 Parse 必须被忽略。
    send_parse(&mut stream, "", "SELECT 1", &[]);
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');

    send_parse(&mut stream, "", "SELECT 1", &[]);
    expect_kind(&mut stream, b'1');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
}

#[test]
fn execute_max_rows_suspends_portal() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE c (id BIGINT PRIMARY KEY); INSERT INTO c VALUES (1); INSERT INTO c VALUES (2); INSERT INTO c VALUES (3)",
    );
    read_until_ready(&mut stream);

    send_parse(&mut stream, "", "SELECT id FROM c ORDER BY id", &[]);
    expect_kind(&mut stream, b'1');
    send_bind(&mut stream, "", "", &[], &[], &[]);
    expect_kind(&mut stream, b'2');

    send_execute(&mut stream, "", 2);
    expect_kind(&mut stream, b'T');
    expect_kind(&mut stream, b'D');
    expect_kind(&mut stream, b'D');
    expect_kind(&mut stream, b's');

    send_execute(&mut stream, "", 2);
    expect_kind(&mut stream, b'D');
    expect_kind(&mut stream, b'C');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
}

#[test]
fn binary_parameter_and_result_formats() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "CREATE TABLE c (id BIGINT PRIMARY KEY)");
    read_until_ready(&mut stream);

    send_parse(&mut stream, "", "INSERT INTO c (id) VALUES ($1)", &[23]);
    expect_kind(&mut stream, b'1');
    send_bind(&mut stream, "", "", &[1], &[Some(&7i32.to_be_bytes())], &[]);
    expect_kind(&mut stream, b'2');
    send_execute(&mut stream, "", 0);
    expect_kind(&mut stream, b'C');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');

    send_parse(&mut stream, "", "SELECT id FROM c", &[]);
    expect_kind(&mut stream, b'1');
    send_bind(&mut stream, "", "", &[], &[], &[1]);
    expect_kind(&mut stream, b'2');
    send_execute(&mut stream, "", 0);
    let description = expect_kind(&mut stream, b'T');
    assert_eq!(
        i16::from_be_bytes(description[description.len() - 2..].try_into().unwrap()),
        1
    );
    let data = expect_kind(&mut stream, b'D');
    assert_eq!(
        i32::from_be_bytes(data[2..6].try_into().unwrap()),
        8,
        "binary BIGINT must be eight bytes"
    );
    assert_eq!(i64::from_be_bytes(data[6..14].try_into().unwrap()), 7);
    expect_kind(&mut stream, b'C');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
}

#[test]
fn startup_reports_driver_parameter_statuses() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    let mut payload = Vec::new();
    payload.extend_from_slice(&196608u32.to_be_bytes());
    payload.extend_from_slice(b"user\0test\0application_name\0migration-test\0\0");
    stream
        .write_all(&((payload.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&payload).unwrap();

    let messages = read_until_ready(&mut stream);
    let statuses: Vec<String> = messages
        .iter()
        .filter(|(kind, _)| *kind == b'S')
        .map(|(_, payload)| String::from_utf8_lossy(payload).replace('\0', "="))
        .collect();
    assert!(statuses
        .iter()
        .any(|status| status.starts_with("server_version=")));
    assert!(statuses
        .iter()
        .any(|status| status.starts_with("standard_conforming_strings=on")));
    assert!(statuses
        .iter()
        .any(|status| status == "application_name=migration-test="));
}

#[test]
fn copy_from_stdin_and_to_stdout() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE c (id BIGINT PRIMARY KEY, name TEXT)",
    );
    read_until_ready(&mut stream);

    send_query(&mut stream, "COPY c (id, name) FROM STDIN");
    expect_kind(&mut stream, b'G');
    send(&mut stream, b'd', b"1\talice\n2\tbob\n");
    send(&mut stream, b'c', &[]);
    let complete = expect_kind(&mut stream, b'C');
    assert!(complete.starts_with(b"COPY 2"));
    expect_kind(&mut stream, b'Z');

    send_query(&mut stream, "COPY c TO STDOUT");
    expect_kind(&mut stream, b'H');
    let mut data = Vec::new();
    loop {
        let (kind, payload) = read_message(&mut stream);
        if kind == b'd' {
            data.extend_from_slice(&payload);
        } else if kind == b'c' {
            let complete = read_message(&mut stream);
            assert_eq!(complete.0, b'C');
            break;
        }
    }
    assert_eq!(data, b"1\talice\n2\tbob\n");
    expect_kind(&mut stream, b'Z');
}

#[test]
fn listen_notify_delivers_async_notification() {
    let dir = tempfile::tempdir().unwrap();
    let database = Arc::new(Database::open(dir.path()).unwrap());
    let hub = Arc::new(dayudb_server::NotifyHub::default());
    let listener_socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener_socket.local_addr().unwrap().to_string();
    thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut stream, _)) = listener_socket.accept() {
                let database = Arc::clone(&database);
                let hub = Arc::clone(&hub);
                thread::spawn(move || {
                    let _ = dayudb_server::handshake(
                        &mut stream,
                        &dayudb_server::AuthConfig::default(),
                    );
                    let _ = dayudb_server::serve_connection_with_hub(stream, database, hub);
                });
            }
        }
    });

    let mut listener = TcpStream::connect(&address).unwrap();
    startup(&mut listener);
    send_query(&mut listener, "LISTEN chan");
    let messages = read_until_ready(&mut listener);
    assert!(messages.iter().any(|(kind, _)| *kind == b'C'));

    let mut notifier = TcpStream::connect(&address).unwrap();
    startup(&mut notifier);
    send_query(&mut notifier, "NOTIFY chan, 'hello'");
    read_until_ready(&mut notifier);

    let notification = expect_kind(&mut listener, b'A');
    assert!(notification.windows(5).any(|window| window == b"hello"));
    assert!(notification.windows(4).any(|window| window == b"chan"));
}

#[test]
fn cancel_request_closes_target_connection() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(&address).unwrap();
    let mut payload = Vec::new();
    payload.extend_from_slice(&196608u32.to_be_bytes());
    payload.extend_from_slice(b"user\0test\0\0");
    stream
        .write_all(&((payload.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&payload).unwrap();
    let mut key = None;
    loop {
        let (kind, payload) = read_message(&mut stream);
        if kind == b'K' {
            let pid = i32::from_be_bytes(payload[0..4].try_into().unwrap());
            let secret = u32::from_be_bytes(payload[4..8].try_into().unwrap());
            key = Some((pid, secret));
        }
        if kind == b'Z' {
            break;
        }
    }
    let (pid, secret) = key.expect("BackendKeyData");

    let mut cancel = TcpStream::connect(&address).unwrap();
    let mut request = Vec::new();
    request.extend_from_slice(&16u32.to_be_bytes());
    request.extend_from_slice(&80877102u32.to_be_bytes());
    request.extend_from_slice(&pid.to_be_bytes());
    request.extend_from_slice(&secret.to_be_bytes());
    cancel.write_all(&request).unwrap();
    drop(cancel);

    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let mut byte = [0u8; 1];
    let result = stream.read(&mut byte);
    assert!(matches!(result, Ok(0) | Err(_)));
}
