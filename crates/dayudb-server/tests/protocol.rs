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
            let handshake =
                dayudb_server::handshake(&mut stream, &dayudb_server::AuthConfig::default());
            let _ = dayudb_server::serve_connection(stream, database);
            drop(handshake);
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
                    let handshake = dayudb_server::handshake(
                        &mut stream,
                        &dayudb_server::AuthConfig::default(),
                    );
                    let _ = dayudb_server::serve_connection(stream, db);
                    drop(handshake);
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
    send_describe(&mut stream, b'P', "");
    expect_kind(&mut stream, b'T');

    send_execute(&mut stream, "", 2);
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
    send_describe(&mut stream, b'P', "");
    let description = expect_kind(&mut stream, b'T');
    send_execute(&mut stream, "", 0);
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
                    let handshake = dayudb_server::handshake(
                        &mut stream,
                        &dayudb_server::AuthConfig::default(),
                    );
                    let _ = dayudb_server::serve_connection_with_hub(stream, database, hub);
                    drop(handshake);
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
fn notify_is_discarded_on_rollback_and_sent_on_commit() {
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
                    let handshake = dayudb_server::handshake(
                        &mut stream,
                        &dayudb_server::AuthConfig::default(),
                    );
                    let _ = dayudb_server::serve_connection_with_hub(stream, database, hub);
                    drop(handshake);
                });
            }
        }
    });

    let mut listener = TcpStream::connect(&address).unwrap();
    startup(&mut listener);
    send_query(&mut listener, "LISTEN chan_rb");
    read_until_ready(&mut listener);

    let mut notifier = TcpStream::connect(&address).unwrap();
    startup(&mut notifier);
    // 事务内 NOTIFY + ROLLBACK：不应投递。
    send_query(&mut notifier, "BEGIN; NOTIFY chan_rb, 'dropped'; ROLLBACK");
    read_until_ready(&mut notifier);
    // 事务内 NOTIFY + COMMIT：提交后投递。
    send_query(&mut notifier, "BEGIN; NOTIFY chan_rb, 'kept'; COMMIT");
    read_until_ready(&mut notifier);

    let notification = expect_kind(&mut listener, b'A');
    assert!(notification.windows(4).any(|window| window == b"kept"));
    assert!(!notification.windows(7).any(|window| window == b"dropped"));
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

fn single_value(messages: &[(u8, Vec<u8>)]) -> String {
    let (_, payload) = messages
        .iter()
        .find(|(kind, _)| *kind == b'D')
        .expect("expected a DataRow");
    let length = i32::from_be_bytes(payload[2..6].try_into().unwrap()) as usize;
    String::from_utf8(payload[6..6 + length].to_vec()).unwrap()
}

fn ready_status(messages: &[(u8, Vec<u8>)]) -> u8 {
    let (_, payload) = messages.last().expect("expected ReadyForQuery");
    payload[0]
}

#[test]
fn simple_query_batch_rolls_back_on_error() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE t (id BIGINT PRIMARY KEY); INSERT INTO t VALUES (1); SELECT * FROM missing",
    );
    let messages = read_until_ready(&mut stream);
    assert!(
        messages.iter().any(|(kind, _)| *kind == b'E'),
        "{messages:?}"
    );
    assert_eq!(ready_status(&messages), b'I');

    // 整串回滚：建表与插入都不留下。
    send_query(&mut stream, "SELECT count(*) FROM t");
    let messages = read_until_ready(&mut stream);
    assert!(messages.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(ready_status(&messages), b'I');
}

#[test]
fn simple_query_batch_commits_on_success() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE t (id BIGINT PRIMARY KEY); INSERT INTO t VALUES (1)",
    );
    let messages = read_until_ready(&mut stream);
    assert!(!messages.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(ready_status(&messages), b'I');

    send_query(&mut stream, "SELECT count(*) FROM t");
    let messages = read_until_ready(&mut stream);
    assert_eq!(single_value(&messages), "1");
}

#[test]
fn begin_and_commit_inside_simple_batch() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    read_until_ready(&mut stream);

    // COMMIT 之后的语句重新进入隐式事务，正常提交。
    send_query(
        &mut stream,
        "BEGIN; INSERT INTO t VALUES (1); COMMIT; INSERT INTO t VALUES (2)",
    );
    let messages = read_until_ready(&mut stream);
    assert!(!messages.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(ready_status(&messages), b'I');

    // ROLLBACK 之后的查询在同一个串里仍可执行。
    send_query(
        &mut stream,
        "BEGIN; INSERT INTO t VALUES (3); ROLLBACK; SELECT count(*) FROM t",
    );
    let messages = read_until_ready(&mut stream);
    assert!(!messages.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(single_value(&messages), "2");
}

#[test]
fn extended_query_cycle_rolls_back_on_error() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    read_until_ready(&mut stream);

    // 周期 A：插入 1，Sync 提交。
    send_parse(&mut stream, "", "INSERT INTO t VALUES (1)", &[]);
    send_bind(&mut stream, "", "", &[], &[], &[]);
    send_execute(&mut stream, "", 0);
    send_sync(&mut stream);
    let messages = read_until_ready(&mut stream);
    assert!(!messages.iter().any(|(kind, _)| *kind == b'E'));

    // 周期 B：插入 2 后失败，Sync 回滚整个周期。
    send_parse(&mut stream, "", "INSERT INTO t VALUES (2)", &[]);
    send_bind(&mut stream, "", "", &[], &[], &[]);
    send_execute(&mut stream, "", 0);
    send_parse(&mut stream, "", "SELECT * FROM missing", &[]);
    send_bind(&mut stream, "", "", &[], &[], &[]);
    send_execute(&mut stream, "", 0);
    send_sync(&mut stream);
    let messages = read_until_ready(&mut stream);
    assert!(
        messages.iter().any(|(kind, _)| *kind == b'E'),
        "{messages:?}"
    );

    // 只有周期 A 的写入可见。
    send_query(&mut stream, "SELECT count(*) FROM t");
    let messages = read_until_ready(&mut stream);
    assert_eq!(single_value(&messages), "1");
}

#[test]
fn describe_does_not_execute_and_supports_returning() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "CREATE SEQUENCE s");
    read_until_ready(&mut stream);
    send_query(&mut stream, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    read_until_ready(&mut stream);

    // Describe 一条带 nextval 的 INSERT：不执行，序列不应被推进。
    send_parse(
        &mut stream,
        "",
        "INSERT INTO t (id) VALUES (nextval('s'))",
        &[],
    );
    send_describe(&mut stream, b'S', "");
    send_sync(&mut stream);
    let messages = read_until_ready(&mut stream);
    assert!(messages.iter().any(|(kind, _)| *kind == b't'));
    assert!(messages.iter().any(|(kind, _)| *kind == b'n'));

    send_query(&mut stream, "SELECT nextval('s')");
    let messages = read_until_ready(&mut stream);
    assert_eq!(single_value(&messages), "1");

    // INSERT ... RETURNING 的 Describe 必须返回 RowDescription，而不是 NoData。
    send_parse(
        &mut stream,
        "",
        "INSERT INTO t (id) VALUES (1) RETURNING id",
        &[],
    );
    send_describe(&mut stream, b'S', "");
    send_sync(&mut stream);
    let messages = read_until_ready(&mut stream);
    let (_, payload) = messages
        .iter()
        .find(|(kind, _)| *kind == b'T')
        .expect("expected RowDescription for RETURNING");
    assert!(String::from_utf8_lossy(payload).contains("id"));
}

#[test]
fn parameter_types_are_inferred() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE t (id BIGINT PRIMARY KEY); INSERT INTO t VALUES (7)",
    );
    read_until_ready(&mut stream);

    // 客户端不指定参数类型（OID 0），由服务端推断。
    send_parse(&mut stream, "", "SELECT id FROM t WHERE id = $1", &[0]);
    expect_kind(&mut stream, b'1');
    send_describe(&mut stream, b'S', "");
    let payload = expect_kind(&mut stream, b't');
    assert_eq!(u16::from_be_bytes([payload[0], payload[1]]), 1);
    assert_eq!(
        u32::from_be_bytes(payload[2..6].try_into().unwrap()),
        20,
        "BIGINT parameter should be inferred as OID 20"
    );
    expect_kind(&mut stream, b'T');

    // 按推断出的 OID 20 用二进制格式绑定。
    send_bind(&mut stream, "", "", &[1], &[Some(&7i64.to_be_bytes())], &[]);
    expect_kind(&mut stream, b'2');
    send_execute(&mut stream, "", 0);
    send_sync(&mut stream);
    let messages = read_until_ready(&mut stream);
    assert!(!messages.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(single_value(&messages), "7");
}

#[test]
fn portal_is_dropped_when_transaction_ends() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    read_until_ready(&mut stream);

    send_query(&mut stream, "BEGIN");
    let messages = read_until_ready(&mut stream);
    assert_eq!(ready_status(&messages), b'T');

    send_parse(&mut stream, "s1", "SELECT 1", &[]);
    expect_kind(&mut stream, b'1');
    send_bind(&mut stream, "p1", "s1", &[], &[], &[]);
    expect_kind(&mut stream, b'2');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');

    send_query(&mut stream, "COMMIT");
    let messages = read_until_ready(&mut stream);
    assert_eq!(ready_status(&messages), b'I');

    send_execute(&mut stream, "p1", 0);
    send_sync(&mut stream);
    let messages = read_until_ready(&mut stream);
    let (_, payload) = messages
        .iter()
        .find(|(kind, _)| *kind == b'E')
        .expect("portal should be dropped after COMMIT");
    assert!(String::from_utf8_lossy(payload).contains("26000"));
}

#[test]
fn jsonb_binary_roundtrip_has_version_byte() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE j (id BIGINT PRIMARY KEY, n JSONB)",
    );
    read_until_ready(&mut stream);

    // 二进制参数：版本字节 1 + 文本
    let mut param = vec![1u8];
    param.extend_from_slice(br#"{"a": 1}"#);
    send_parse(
        &mut stream,
        "",
        "INSERT INTO j VALUES ($1, $2)",
        &[20, 3802],
    );
    expect_kind(&mut stream, b'1');
    send_bind(
        &mut stream,
        "",
        "",
        &[1],
        &[Some(&2i64.to_be_bytes()[..]), Some(param.as_slice())],
        &[],
    );
    expect_kind(&mut stream, b'2');
    send_execute(&mut stream, "", 0);
    expect_kind(&mut stream, b'C');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');

    // 二进制结果：版本字节 + 文本
    send_parse(&mut stream, "", "SELECT n FROM j", &[]);
    expect_kind(&mut stream, b'1');
    send_bind(&mut stream, "", "", &[], &[], &[1]);
    expect_kind(&mut stream, b'2');
    send_describe(&mut stream, b'P', "");
    let description = expect_kind(&mut stream, b'T');
    assert_eq!(
        i16::from_be_bytes(description[description.len() - 2..].try_into().unwrap()),
        1
    );
    send_execute(&mut stream, "", 0);
    let data = expect_kind(&mut stream, b'D');
    let length = i32::from_be_bytes(data[2..6].try_into().unwrap()) as usize;
    assert_eq!(data[6], 1, "jsonb binary must start with version byte");
    let text = std::str::from_utf8(&data[7..6 + length]).unwrap();
    assert!(text.contains("\"a\""), "unexpected jsonb text: {text}");
    expect_kind(&mut stream, b'C');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
}

fn data_row_text(payload: &[u8]) -> String {
    let length = i32::from_be_bytes(payload[2..6].try_into().unwrap()) as usize;
    String::from_utf8(payload[6..6 + length].to_vec()).unwrap()
}

#[test]
fn simple_select_streams_portal_batches() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "CREATE TABLE s (id BIGINT PRIMARY KEY)");
    read_until_ready(&mut stream);
    for id in 0..5 {
        send_query(&mut stream, &format!("INSERT INTO s VALUES ({id})"));
        read_until_ready(&mut stream);
    }

    send_parse(&mut stream, "", "SELECT id FROM s", &[]);
    expect_kind(&mut stream, b'1');
    send_bind(&mut stream, "", "", &[], &[], &[]);
    expect_kind(&mut stream, b'2');
    send_describe(&mut stream, b'P', "");
    expect_kind(&mut stream, b'T');

    let mut ids = Vec::new();
    for _ in 0..2 {
        send_execute(&mut stream, "", 2);
        for _ in 0..2 {
            ids.push(data_row_text(&expect_kind(&mut stream, b'D')));
        }
        expect_kind(&mut stream, b's');
    }
    send_execute(&mut stream, "", 2);
    ids.push(data_row_text(&expect_kind(&mut stream, b'D')));
    let complete = expect_kind(&mut stream, b'C');
    assert!(String::from_utf8_lossy(&complete).contains("SELECT 5"));

    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
    assert_eq!(ids, ["0", "1", "2", "3", "4"]);
}

#[test]
fn ordered_select_still_uses_materialized_batches() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE s (id BIGINT PRIMARY KEY); INSERT INTO s VALUES (2); INSERT INTO s VALUES (1)",
    );
    read_until_ready(&mut stream);

    send_parse(&mut stream, "", "SELECT id FROM s ORDER BY id", &[]);
    expect_kind(&mut stream, b'1');
    send_bind(&mut stream, "", "", &[], &[], &[]);
    expect_kind(&mut stream, b'2');
    send_describe(&mut stream, b'P', "");
    expect_kind(&mut stream, b'T');

    send_execute(&mut stream, "", 1);
    assert_eq!(data_row_text(&expect_kind(&mut stream, b'D')), "1");
    expect_kind(&mut stream, b's');

    send_execute(&mut stream, "", 1);
    assert_eq!(data_row_text(&expect_kind(&mut stream, b'D')), "2");
    expect_kind(&mut stream, b'C');

    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
}

#[test]
fn set_parameter_errors_are_reported_to_clients() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    for (sql, expected) in [
        ("SET work_mem = '4MB'", "0A000"),
        ("SET no_such_param = 1", "42704"),
        ("SET server_version = '15.0'", "55P02"),
        ("SET statement_timeout = 'soon'", "22023"),
        ("SHOW no_such_param", "42704"),
        ("RESET no_such_param", "42704"),
    ] {
        send_query(&mut stream, sql);
        let messages = read_until_ready(&mut stream);
        let error = messages
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap_or_else(|| panic!("expected ErrorResponse for {sql}"));
        assert_eq!(error_field(&error.1, b'C'), expected, "statement: {sql}");
    }

    // 协议下每条简单查询批次都有隐式事务：SET LOCAL 不泄漏到下一个批次。
    send_query(&mut stream, "SET LOCAL application_name = 'local-only'");
    read_until_ready(&mut stream);
    send_query(&mut stream, "SHOW application_name");
    let messages = read_until_ready(&mut stream);
    let data = messages
        .iter()
        .find(|(kind, _)| *kind == b'D')
        .expect("expected DataRow");
    assert_eq!(data_row_text(&data.1), "");

    send_query(&mut stream, "SET application_name = 'wire'");
    read_until_ready(&mut stream);
    send_query(&mut stream, "SHOW application_name");
    let messages = read_until_ready(&mut stream);
    let data = messages
        .iter()
        .find(|(kind, _)| *kind == b'D')
        .expect("expected DataRow");
    assert_eq!(data_row_text(&data.1), "wire");
}

fn error_field(payload: &[u8], tag: u8) -> String {
    let mut cursor = 0;
    while cursor < payload.len() && payload[cursor] != 0 {
        let field = payload[cursor];
        cursor += 1;
        let start = cursor;
        while cursor < payload.len() && payload[cursor] != 0 {
            cursor += 1;
        }
        if field == tag {
            return String::from_utf8_lossy(&payload[start..cursor]).to_string();
        }
        cursor += 1;
    }
    String::new()
}

#[test]
fn unknown_schema_is_reported_instead_of_falling_back() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    read_until_ready(&mut stream);
    send_query(&mut stream, "SELECT * FROM other.t");
    let messages = read_until_ready(&mut stream);
    let error = messages
        .iter()
        .find(|(kind, _)| *kind == b'E')
        .expect("expected ErrorResponse");
    assert_eq!(error_field(&error.1, b'C'), "3F000");
    assert!(error_field(&error.1, b'M').contains("other"));
}

fn parse_row_fields(payload: &[u8]) -> Vec<(String, u32, i16, i32, i16)> {
    let count = u16::from_be_bytes([payload[0], payload[1]]) as usize;
    let mut cursor = 2;
    let mut fields = Vec::new();
    for _ in 0..count {
        let start = cursor;
        while payload[cursor] != 0 {
            cursor += 1;
        }
        let name = String::from_utf8(payload[start..cursor].to_vec()).unwrap();
        cursor += 1;
        cursor += 4; // table oid
        cursor += 2; // attnum
        let oid = u32::from_be_bytes(payload[cursor..cursor + 4].try_into().unwrap());
        cursor += 4;
        let size = i16::from_be_bytes(payload[cursor..cursor + 2].try_into().unwrap());
        cursor += 2;
        let modifier = i32::from_be_bytes(payload[cursor..cursor + 4].try_into().unwrap());
        cursor += 4;
        cursor += 2; // format
        fields.push((name, oid, size, modifier, 0));
    }
    fields
}

#[test]
fn row_description_uses_declared_types() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE typed (id BIGINT PRIMARY KEY, s SMALLINT, i INTEGER, b BIGINT, \
         v VARCHAR(5), c CHAR(3), n NUMERIC(10,2), r REAL)",
    );
    read_until_ready(&mut stream);

    send_query(&mut stream, "SELECT s, i, b, v, c, n, r FROM typed");
    let messages = read_until_ready(&mut stream);
    let description = messages
        .iter()
        .find(|(kind, _)| *kind == b'T')
        .expect("expected RowDescription");
    let fields = parse_row_fields(&description.1);
    let expected = [
        ("s", 21, 2, -1),
        ("i", 23, 4, -1),
        ("b", 20, 8, -1),
        ("v", 1043, -1, 9),
        ("c", 1042, -1, 7),
        ("n", 1700, -1, 655_366),
        ("r", 700, 4, -1),
    ];
    assert_eq!(fields.len(), expected.len());
    for (field, (name, oid, size, modifier)) in fields.iter().zip(expected) {
        assert_eq!(field.0, name);
        assert_eq!(field.1, oid, "oid for {name}");
        assert_eq!(field.2, size, "size for {name}");
        assert_eq!(field.3, modifier, "typmod for {name}");
    }

    send_query(&mut stream, "SELECT 1");
    let messages = read_until_ready(&mut stream);
    let description = messages.iter().find(|(kind, _)| *kind == b'T').unwrap();
    assert_eq!(parse_row_fields(&description.1)[0].1, 20);
}

#[test]
fn binary_int4_uses_four_bytes() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE typed (id BIGINT PRIMARY KEY, i INTEGER); INSERT INTO typed VALUES (1, 42)",
    );
    read_until_ready(&mut stream);

    send_parse(&mut stream, "", "SELECT i FROM typed", &[]);
    expect_kind(&mut stream, b'1');
    send_bind(&mut stream, "", "", &[], &[], &[1]);
    expect_kind(&mut stream, b'2');
    send_describe(&mut stream, b'P', "");
    expect_kind(&mut stream, b'T');
    send_execute(&mut stream, "", 0);
    let data = expect_kind(&mut stream, b'D');
    let length = i32::from_be_bytes(data[2..6].try_into().unwrap());
    assert_eq!(length, 4);
    assert_eq!(i32::from_be_bytes(data[6..10].try_into().unwrap()), 42);
    expect_kind(&mut stream, b'C');
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
}

#[test]
fn describe_reports_declared_types_without_executing() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE typed (id BIGINT PRIMARY KEY, i INTEGER)",
    );
    read_until_ready(&mut stream);

    send_parse(&mut stream, "", "SELECT i FROM typed", &[]);
    expect_kind(&mut stream, b'1');
    send_describe(&mut stream, b'S', "");
    expect_kind(&mut stream, b't');
    let fields = parse_row_fields(&expect_kind(&mut stream, b'T'));
    assert_eq!(fields[0].1, 23);
    assert_eq!(fields[0].2, 4);
    send_sync(&mut stream);
    expect_kind(&mut stream, b'Z');
}

#[test]
fn error_response_includes_detail_and_hint() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE t (id BIGINT PRIMARY KEY, n BIGINT); INSERT INTO t VALUES (1, 0)",
    );
    read_until_ready(&mut stream);

    send_query(&mut stream, "INSERT INTO t VALUES (1, 5)");
    let messages = read_until_ready(&mut stream);
    let error = messages.iter().find(|(kind, _)| *kind == b'E').unwrap();
    assert_eq!(error_field(&error.1, b'C'), "23505");
    assert_eq!(error_field(&error.1, b'D'), "Key (id)=(1) already exists.");

    send_query(&mut stream, "INSERT INTO t VALUES (2, TRUE)");
    let messages = read_until_ready(&mut stream);
    let error = messages.iter().find(|(kind, _)| *kind == b'E').unwrap();
    assert_eq!(error_field(&error.1, b'C'), "42804");
    assert_eq!(
        error_field(&error.1, b'H'),
        "You will need to rewrite or cast the expression."
    );

    send_query(&mut stream, "SET no_such_param = 1");
    let messages = read_until_ready(&mut stream);
    let error = messages.iter().find(|(kind, _)| *kind == b'E').unwrap();
    assert_eq!(error_field(&error.1, b'C'), "42704");
    assert!(error_field(&error.1, b'D').is_empty());
    assert!(error_field(&error.1, b'H').is_empty());
}

#[test]
fn foreign_key_violation_has_detail() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(
        &mut stream,
        "CREATE TABLE parent (id BIGINT PRIMARY KEY); \
         CREATE TABLE child (id BIGINT PRIMARY KEY, pid BIGINT REFERENCES parent(id))",
    );
    read_until_ready(&mut stream);

    send_query(&mut stream, "INSERT INTO child VALUES (1, 99)");
    let messages = read_until_ready(&mut stream);
    let error = messages.iter().find(|(kind, _)| *kind == b'E').unwrap();
    assert_eq!(error_field(&error.1, b'C'), "23503");
    let detail = error_field(&error.1, b'D');
    assert!(detail.contains("Key (pid)=(99)"), "detail: {detail}");
    assert!(detail.contains("parent"), "detail: {detail}");
}

#[test]
fn syntax_error_position_is_character_based() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    startup(&mut stream);

    send_query(&mut stream, "SELECT '中' FROM");
    let messages = read_until_ready(&mut stream);
    let error = messages.iter().find(|(kind, _)| *kind == b'E').unwrap();
    assert_eq!(error_field(&error.1, b'C'), "42601");
    assert_eq!(error_field(&error.1, b'P'), "16");
}

#[test]
fn unsupported_startup_parameters_are_rejected() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    let mut payload = Vec::new();
    payload.extend_from_slice(&196608u32.to_be_bytes());
    payload.extend_from_slice(b"user\0test\0replication\0database\0\0");
    stream
        .write_all(&((payload.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&payload).unwrap();
    let (kind, body) = read_message(&mut stream);
    assert_eq!(kind, b'E');
    assert_eq!(error_field(&body, b'C'), "0A000");
}

#[test]
fn non_utf8_client_encoding_is_rejected() {
    let (_dir, address) = start_server();
    let mut stream = TcpStream::connect(address).unwrap();
    let mut payload = Vec::new();
    payload.extend_from_slice(&196608u32.to_be_bytes());
    payload.extend_from_slice(b"user\0test\0client_encoding\0LATIN1\0\0");
    stream
        .write_all(&((payload.len() + 4) as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&payload).unwrap();
    let (kind, body) = read_message(&mut stream);
    assert_eq!(kind, b'E');
    assert_eq!(error_field(&body, b'C'), "0A000");
}
