# dayudb（大鱼数据库）

纯 Rust 编写的**单机**关系型数据库，嵌入式与服务端共用同一内核。

> **定位**：嵌入式优先、单进程、LSM 内核的关系型数据库；对外提供 **PostgreSQL v3 线协议**
> 与一份明确可测的**客户端兼容契约**。
> 兼容的是**协议与客户端**，不是 PostgreSQL 的实现、全部特性与运维生态。

## 不是什么

- 不是 PostgreSQL 的分支或替代实现：存储、事务、执行器都不同，没有 `xmin/xmax`、VACUUM、WAL 归档。
- 不支持 `pg_dump` / `pg_basebackup` / 复制 / 扩展 / `SERIALIZABLE`。
- 不做分布式与多主。

完整的兼容边界见 [`docs/compatibility.md`](docs/compatibility.md)，
SQL 与类型清单见 [`docs/sql-surface.md`](docs/sql-surface.md)、[`docs/type-mapping.md`](docs/type-mapping.md)。

## 现在能做什么

| 领域 | 能力 |
| --- | --- |
| 存储 | Fjall（纯 Rust LSM）、revisioned 磁盘格式、目录独占锁、`kill -9` 后已提交事务可恢复 |
| 类型 | `BIGINT`、`DOUBLE`、`NUMERIC(p,s)`、`TEXT`、`BOOLEAN`、`DATE`、`TIME`、`TIMESTAMP`、`TIMESTAMPTZ`、`INTERVAL`、`BYTEA`、`JSONB`、`UUID`；`ENUM`/`DOMAIN` 作为 Catalog 对象（存储为 `TEXT`） |
| 表 | 主键（必须有）、`UNIQUE`、`NOT NULL`、`CHECK`、外键与级联、`ALTER TABLE`（改名/增删列/默认值/约束）、`TRUNCATE` |
| 查询 | 内外连接、子查询、聚合、`GROUP BY`/`HAVING`、`DISTINCT`、`UNION/INTERSECT/EXCEPT`、视图、派生表、`LIMIT/OFFSET`、`FOR UPDATE/SHARE` |
| 写入 | `INSERT/UPDATE/DELETE ... RETURNING`、`ON CONFLICT`、`MERGE` |
| 高级对象 | 物化视图、生成列、分区表（RANGE/LIST，无裁剪）、用户函数与行级触发器（SQL / PL-pgSQL 子集）、RLS、角色与表级权限 |
| 事务 | `READ COMMITTED`（默认）、`REPEATABLE READ`、行锁、死锁检测 `40P01`、锁超时 `55P03`、savepoint |
| 优化 | `ANALYZE` 采样统计（MCV + 等深直方图）、代价估算、索引选择、`EXPLAIN [ANALYZE]` |
| 服务端 | pgwire v3 全部报文、trust / SCRAM-SHA-256、TLS、`COPY`（文本/CSV）、游标、`PREPARE`、`LISTEN/NOTIFY`、取消请求、`pg_catalog`/`information_schema` 只读投影 |
| 运维 | 逻辑备份/恢复、KV 级物理快照、CDC、PITR 重放、审计日志（哈希链）、`pg_stat_activity`、`pg_stat_user_tables`、`pg_settings` |

**当前不承诺**：数组运算符（`@>`/`<@`/`&&`）与多维数组、窗口套聚合、
递归 CTE 的 `INTERSECT`/`EXCEPT`、`COPY ... FORMAT binary`、
`pg_dump`/`pg_basebackup`、`SERIALIZABLE`、在线 DDL。
逐条状态以 `docs/sql-surface.md` 为准，并发/事务语义见 `docs/acid.md`。

## 构建与测试

```bash
cargo build --release
cargo test --workspace
./scripts/test-mem    # 限内存（默认 4 GiB 地址空间 + 4 线程）跑全套测试，防止拖垮主机
./scripts/ci          # fmt + 依赖方向 + clippy + 限内存测试 + 客户端冒烟 + openspec 校验
./scripts/compat      # 真实客户端兼容矩阵（psql/psycopg/asyncpg/SQLAlchemy/JDBC/node）
./scripts/bench       # 性能基线（point/scan/insert/mixed）
./scripts/pg-regress  # 启动临时服务端跑 pg_regress 适配子集（需 PostgreSQL 客户端工具）
```

## 嵌入使用

```rust
use dayudb::{Database, Value};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = Database::open("./data")?;
    let mut conn = db.connect();

    conn.execute(
        "CREATE TABLE fish (id BIGINT PRIMARY KEY, name TEXT NOT NULL)",
        &[],
    )?;
    conn.execute(
        "INSERT INTO fish (id, name) VALUES ($1, $2)",
        &[Value::BigInt(1), Value::Text("大鱼".into())],
    )?;

    let result = conn.query("SELECT id, name FROM fish ORDER BY id", &[])?;
    for row in result.rows {
        println!("{row:?}");
    }
    Ok(())
}
```

同一数据目录同一时间只允许一个进程打开。

## 服务端

```bash
# trust 模式（默认，仅本地/可信网络）
cargo run -p dayudb-server -- --data ./data --listen 127.0.0.1:7890

# SCRAM-SHA-256 模式
cargo run -p dayudb-server -- --data ./data --listen 127.0.0.1:7890 \
  --user fish --password secret
```

```bash
psql "host=127.0.0.1 port=7890 user=test dbname=test" \
  -c "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT);" \
  -c "INSERT INTO t VALUES (1, 'fish');" \
  -c "SELECT * FROM t;"
```

- 认证只有单用户模式；`CREATE ROLE` 的角色只用于权限与 RLS，不能登录。
- `database` 参数被忽略，始终是同一个库。
- `server_version` 报 `16.0`，`SELECT version()` 会显示 `dayudb` 后缀。
- 未提供 `--password` 时为 trust；提供后启用 SCRAM-SHA-256。

启用 TLS：

```bash
openssl req -x509 -newkey rsa:2048 -nodes \
  -keyout key.pem -out cert.pem -days 1 -subj "/CN=localhost"
dayudb-server --data ./data --tls-cert cert.pem --tls-key key.pem \
  --user fish --password secret
psql "host=127.0.0.1 port=7890 user=fish dbname=test sslmode=require"
```

## 命令行

```bash
dayudb ./data -c "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)"
dayudb ./data -c "INSERT INTO t VALUES (1, 'alice'), (2, NULL)"
dayudb ./data -c "SELECT id, name FROM t ORDER BY id"

dayudb ./data                      # 交互式 REPL（\q 退出，\? 帮助）
dayudb ./data --backup dump.sql    # 逻辑备份（在线，单读快照）
dayudb ./data --restore dump.sql   # 逻辑恢复（单事务）
dayudb ./data --physical-backup snap.bin          # KV 级物理快照（离线）
dayudb ./data --export-changes chg.bin --since N  # 变更导出（PITR）
dayudb ./data --csn                # 当前 CSN
dayudb ./data --changes --since 0  # CDC
dayudb ./data --audit              # 审计事件（TSV）
dayudb ./data --verify-audit       # 校验审计哈希链
```

非交互模式输出 TSV，NULL 显示为 `\N`；SQL 错误写 stderr 并以非零码退出。

## 文档

| 文件 | 内容 |
| --- | --- |
| [`PLAN.md`](PLAN.md) | 定位、现状、工作流 R0–R7、存储决策、非目标 |
| [`docs/acid.md`](docs/acid.md) | ACID 契约、隔离级别矩阵、约束并发语义、不承诺的兼容项 |
| [`docs/architecture.md`](docs/architecture.md) | crate 分层、请求路径、执行器形态、与 PG 的架构差异 |
| [`docs/compatibility.md`](docs/compatibility.md) | 五层兼容契约、客户端分级、已知缺口、不承诺清单 |
| [`docs/sql-surface.md`](docs/sql-surface.md) | 语句/表达式/函数的实测支持矩阵 |
| [`docs/type-mapping.md`](docs/type-mapping.md) | 类型折叠、OID、二进制格式、隐式转换 |
| [`docs/storage-format.md`](docs/storage-format.md) | key 布局与磁盘编码 |
| [`docs/operations.md`](docs/operations.md) | 启动、认证、备份恢复、监控、PITR 边界、客户端矩阵 |
| [`tests/compat/`](tests/compat/README.md) | 客户端兼容矩阵脚本与检查内容 |
| [`tests/bench/`](tests/bench/README.md) | 性能基线、阈值与当前参考值 |

## 许可

MIT OR Apache-2.0。
