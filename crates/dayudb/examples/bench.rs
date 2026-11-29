//! dayudb 基准：点查、范围扫描、插入、混合 OLTP。
//!
//! ```bash
//! cargo run --release -p dayudb --example bench -- \
//!   --workload mixed --rows 10000 --ops 5000 --threads 4 --durability buffered --json
//! ```

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dayudb::{Database, Durability, Options, Session, Value};

struct Args {
    workload: String,
    rows: i64,
    ops: usize,
    threads: usize,
    durability: Durability,
    data: Option<PathBuf>,
    json: bool,
    keep: bool,
}

fn parse_args() -> Args {
    let mut args = Args {
        workload: "point".into(),
        rows: 10_000,
        ops: 5_000,
        threads: 4,
        durability: Durability::Buffered,
        data: None,
        json: false,
        keep: false,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--workload" => args.workload = iter.next().expect("--workload needs a value"),
            "--rows" => args.rows = iter.next().expect("--rows").parse().expect("rows"),
            "--ops" => args.ops = iter.next().expect("--ops").parse().expect("ops"),
            "--threads" => args.threads = iter.next().expect("--threads").parse().expect("threads"),
            "--durability" => {
                args.durability = match iter.next().expect("--durability").as_str() {
                    "buffered" => Durability::Buffered,
                    "sync" => Durability::Sync,
                    other => panic!("unknown durability {other}"),
                }
            }
            "--data" => args.data = Some(PathBuf::from(iter.next().expect("--data"))),
            "--json" => args.json = true,
            "--keep" => args.keep = true,
            "--help" | "-h" => {
                println!(
                    "usage: bench [--workload point|scan|insert|mixed] [--rows N] [--ops N]\n\
                     \x20            [--threads N] [--durability sync|buffered] [--data DIR]\n\
                     \x20            [--json] [--keep]"
                );
                std::process::exit(0);
            }
            other => panic!("unknown argument {other}"),
        }
    }
    args
}

fn main() {
    let args = parse_args();
    let path = args.data.clone().unwrap_or_else(|| {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("dayudb-bench-{}-{stamp}", std::process::id()))
    });
    if path.exists() {
        std::fs::remove_dir_all(&path).expect("clean bench directory");
    }
    std::fs::create_dir_all(&path).expect("create bench directory");

    let database = Database::open_with(
        &path,
        Options {
            durability: args.durability,
            max_txn_age: None,
            audit: dayudb::AuditMode::Off,
        },
    )
    .expect("open database");

    let (elapsed, mut latencies, total_ops) = match args.workload.as_str() {
        "point" => run_point(&database, &args),
        "scan" => run_scan(&database, &args),
        "insert" => run_insert(&database, &args),
        "mixed" => run_mixed(&database, &args),
        other => panic!("unknown workload {other}"),
    };

    latencies.sort_unstable();
    let percentile = |ratio: f64| -> u64 {
        if latencies.is_empty() {
            return 0;
        }
        let index = ((latencies.len() as f64 * ratio) as usize).min(latencies.len() - 1);
        latencies[index]
    };
    let elapsed_ms = elapsed.as_secs_f64() * 1000.0;
    let ops_per_sec = total_ops as f64 / elapsed.as_secs_f64().max(f64::EPSILON);

    if args.json {
        println!(
            "{{\"workload\":\"{}\",\"rows\":{},\"ops\":{},\"threads\":{},\"durability\":\"{}\",\
             \"elapsed_ms\":{:.1},\"ops_per_sec\":{:.1},\"p50_us\":{},\"p99_us\":{}}}",
            args.workload,
            args.rows,
            total_ops,
            args.threads,
            match args.durability {
                Durability::Sync => "sync",
                Durability::Buffered => "buffered",
            },
            elapsed_ms,
            ops_per_sec,
            percentile(0.50),
            percentile(0.99)
        );
    } else {
        println!(
            "workload={} rows={} ops={} threads={} durability={:?} {:.0} ops/s p50={}us p99={}us",
            args.workload,
            args.rows,
            total_ops,
            args.threads,
            args.durability,
            ops_per_sec,
            percentile(0.50),
            percentile(0.99)
        );
    }

    drop(database);
    if !args.keep && args.data.is_none() {
        let _ = std::fs::remove_dir_all(&path);
    }
}

fn preload(session: &mut Session, rows: i64) {
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    session.execute("BEGIN", &[]).unwrap();
    for id in 0..rows {
        session
            .execute(
                "INSERT INTO t VALUES ($1, $2)",
                &[Value::BigInt(id), Value::Text(format!("row-{id}"))],
            )
            .unwrap();
    }
    session.execute("COMMIT", &[]).unwrap();
    session.execute("ANALYZE t", &[]).unwrap();
}

/// 确定性伪随机，避免引入额外依赖。
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn pick(&mut self, rows: i64) -> i64 {
        (self.next() % rows as u64) as i64
    }
}

fn measure(ops: usize, mut operation: impl FnMut()) -> (Duration, Vec<u64>) {
    let mut latencies = Vec::with_capacity(ops);
    let start = Instant::now();
    for _ in 0..ops {
        let begin = Instant::now();
        operation();
        latencies.push(begin.elapsed().as_micros() as u64);
    }
    (start.elapsed(), latencies)
}

fn run_point(database: &Database, args: &Args) -> (Duration, Vec<u64>, usize) {
    let mut session = database.connect();
    preload(&mut session, args.rows);
    let mut rng = Lcg(42);
    let sql = "SELECT name FROM t WHERE id = $1";
    let (elapsed, latencies) = measure(args.ops, || {
        let id = rng.pick(args.rows);
        let result = session.query(sql, &[Value::BigInt(id)]).unwrap();
        assert_eq!(result.rows.len(), 1);
    });
    (elapsed, latencies, args.ops)
}

fn run_scan(database: &Database, args: &Args) -> (Duration, Vec<u64>, usize) {
    let mut session = database.connect();
    preload(&mut session, args.rows);
    let sql = "SELECT id FROM t LIMIT 10";
    let (elapsed, latencies) = measure(args.ops, || {
        let result = session.query(sql, &[]).unwrap();
        assert_eq!(result.rows.len(), 10);
    });
    (elapsed, latencies, args.ops)
}

fn run_insert(database: &Database, args: &Args) -> (Duration, Vec<u64>, usize) {
    let mut session = database.connect();
    session
        .execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)", &[])
        .unwrap();
    let mut next = 0i64;
    let (elapsed, latencies) = measure(args.ops, || {
        session
            .execute(
                "INSERT INTO t VALUES ($1, $2)",
                &[Value::BigInt(next), Value::Text(format!("row-{next}"))],
            )
            .unwrap();
        next += 1;
    });
    (elapsed, latencies, args.ops)
}

fn run_mixed(database: &Database, args: &Args) -> (Duration, Vec<u64>, usize) {
    {
        let mut session = database.connect();
        preload(&mut session, args.rows);
    }
    let threads = args.threads.max(1);
    let per_thread = args.ops / threads;
    let total_ops = per_thread * threads;
    let database = Arc::new(database.clone());
    let start = Instant::now();
    let mut handles = Vec::new();
    for thread in 0..threads {
        let database = Arc::clone(&database);
        let rows = args.rows;
        handles.push(std::thread::spawn(move || {
            let mut session = database.connect();
            let mut rng = Lcg(1_000 + thread as u64);
            let mut latencies = Vec::with_capacity(per_thread);
            for step in 0..per_thread {
                let begin = Instant::now();
                if step % 5 == 4 {
                    let id = rng.pick(rows);
                    // 并发更新同一行会返回 40001，客户端需要重试。
                    let mut attempts = 0;
                    loop {
                        match session.execute(
                            "UPDATE t SET name = $1 WHERE id = $2",
                            &[Value::Text(format!("v{step}")), Value::BigInt(id)],
                        ) {
                            Ok(_) => break,
                            Err(error) if error.sqlstate() == "40001" && attempts < 10 => {
                                attempts += 1;
                                std::thread::yield_now();
                            }
                            Err(error) => panic!("update failed: {error}"),
                        }
                    }
                } else {
                    let id = rng.pick(rows);
                    let result = session
                        .query("SELECT name FROM t WHERE id = $1", &[Value::BigInt(id)])
                        .unwrap();
                    assert_eq!(result.rows.len(), 1);
                }
                latencies.push(begin.elapsed().as_micros() as u64);
            }
            latencies
        }));
    }
    let mut latencies = Vec::with_capacity(total_ops);
    for handle in handles {
        latencies.extend(handle.join().expect("bench thread"));
    }
    (start.elapsed(), latencies, total_ops)
}
