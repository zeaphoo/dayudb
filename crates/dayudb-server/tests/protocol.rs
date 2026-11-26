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
