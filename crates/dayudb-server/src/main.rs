use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use clap::Parser;
use dayudb::Database;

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
}

fn main() {
    let cli = Cli::parse();
    let database = match Database::open(&cli.data) {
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
    });
    println!("dayudb-server listening on {}", cli.listen);

    let shutdown = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        let _ = signal_hook::flag::register(signal, Arc::clone(&shutdown));
    }
    let _ = listener.set_nonblocking(true);

    while !shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let database = Arc::clone(&database);
                let auth = Arc::clone(&auth);
                thread::spawn(move || {
                    if let Err(error) = dayudb_server::handshake(&mut stream, &auth) {
                        eprintln!("handshake error: {error}");
                        return;
                    }
                    if let Err(error) = dayudb_server::serve_connection(stream, database) {
                        eprintln!("connection error: {error}");
                    }
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => eprintln!("accept error: {error}"),
        }
    }
    println!("dayudb-server shutting down");
}
