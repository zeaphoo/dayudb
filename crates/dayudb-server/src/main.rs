use std::collections::HashMap;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use clap::Parser;
use dayudb::{AuditMode, Database, Durability, Options};

#[derive(Debug, Parser)]
#[command(name = "dayudb-server", about = "dayudb pgwire 服务端", version)]
struct Cli {
    /// 数据目录
    #[arg(long, default_value = "./data")]
    data: PathBuf,

    /// 监听地址
    #[arg(long, default_value = "127.0.0.1:7890")]
    listen: String,

    /// 认证用户名
    #[arg(long, default_value = "dayudb")]
    user: String,

    /// 认证口令；不提供则使用 trust
    #[arg(long)]
    password: Option<String>,

    /// TLS 证书 PEM
    #[arg(long)]
    tls_cert: Option<PathBuf>,

    /// TLS 私钥 PEM
    #[arg(long)]
    tls_key: Option<PathBuf>,

    /// 长事务上限（秒）；超限事务在下一条语句前被回滚，0 表示不限制
    #[arg(long = "max-txn-age", default_value_t = 300)]
    max_txn_age: u64,

    /// 持久化强度：sync（默认）或 buffered（性能优先，掉电可能丢失最近提交）
    #[arg(long = "durability", default_value = "sync")]
    durability: String,

    /// 审计模式：off（默认）、ddl、all
    #[arg(long = "audit-mode", default_value = "off")]
    audit_mode: String,
}

fn main() {
    let cli = Cli::parse();
    let durability = match cli.durability.as_str() {
        "sync" => Durability::Sync,
        "buffered" => Durability::Buffered,
        other => {
            eprintln!("ERROR: unknown durability `{other}` (expected sync or buffered)");
            std::process::exit(1);
        }
    };
    let max_txn_age = (cli.max_txn_age > 0).then(|| Duration::from_secs(cli.max_txn_age));
    let Some(audit) = AuditMode::parse(&cli.audit_mode) else {
        eprintln!(
            "ERROR: unknown audit mode `{}` (expected off, ddl or all)",
            cli.audit_mode
        );
        std::process::exit(1);
    };
    let database = match Database::open_with(
        &cli.data,
        Options {
            durability,
            max_txn_age,
            audit,
        },
    ) {
        Ok(database) => Arc::new(database),
        Err(error) => {
            eprintln!(
                "ERROR: cannot open data directory {}: {error}",
                cli.data.display()
            );
            std::process::exit(1);
        }
    };
    let listener = match TcpListener::bind(&cli.listen) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("ERROR: cannot listen on {}: {error}", cli.listen);
            std::process::exit(1);
        }
    };
    let auth = Arc::new(dayudb_server::AuthConfig {
        user: cli.user,
        password: cli.password,
        roles: None,
    });
    let tls = match (&cli.tls_cert, &cli.tls_key) {
        (Some(cert), Some(key)) => match dayudb_server::load_tls_config(cert, key) {
            Ok(config) => Some(config),
            Err(error) => {
                eprintln!("ERROR: cannot load TLS config: {error}");
                std::process::exit(1);
            }
        },
        (None, None) => None,
        _ => {
            eprintln!("ERROR: --tls-cert and --tls-key must be provided together");
            std::process::exit(1);
        }
    };
    let hub = Arc::new(dayudb_server::NotifyHub::default());
    println!("dayudb-server listening on {}", cli.listen);

    let shutdown = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        let _ = signal_hook::flag::register(signal, Arc::clone(&shutdown));
    }
    let _ = listener.set_nonblocking(true);
    let active: Arc<Mutex<HashMap<u32, TcpStream>>> = Arc::new(Mutex::new(HashMap::new()));
    let next_connection = AtomicU32::new(1);
    let mut handles = Vec::new();

    while !shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let database = Arc::clone(&database);
                let auth = Arc::clone(&auth);
                let hub = Arc::clone(&hub);
                let tls = tls.clone();
                let active = Arc::clone(&active);
                let id = next_connection.fetch_add(1, Ordering::Relaxed);
                if let Ok(control) = stream.try_clone() {
                    active
                        .lock()
                        .expect("active connections poisoned")
                        .insert(id, control);
                }
                handles.push(thread::spawn(move || {
                    if let Err(error) =
                        dayudb_server::serve_client(stream, &auth, database, hub, tls)
                    {
                        eprintln!("connection error: {error}");
                    }
                    active
                        .lock()
                        .expect("active connections poisoned")
                        .remove(&id);
                }));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => eprintln!("accept error: {error}"),
        }
    }

    // 关闭监听后，让已建立连接在完成当前消息后退出。
    for stream in active.lock().expect("active connections poisoned").values() {
        let _ = stream.shutdown(Shutdown::Both);
    }
    for handle in handles {
        let _ = handle.join();
    }
    println!("dayudb-server shutting down");
}
