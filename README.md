# dayudb（大鱼数据库）

纯 Rust 编写的单机关系型数据库。目标能力对标 PostgreSQL，部分企业特性参考 Oracle；
提供**嵌入式库**与**独立服务端**两种形态，共用同一套内核。

> 当前状态：M4 服务端已完成并归档；M5 已完成 schema 演进、外键、角色与表级权限、
> 行级安全 RLS、`RETURNING`/`ON CONFLICT`；M6 已完成逻辑备份/恢复与监控视图。
> 仍缺：分区表与 `JSONB`/新类型（M5）、物理备份与 PITR、在线 DDL、审计（M6）、
> 向量化与并行执行（M7）。M4 包含 pgwire v3 简单/扩展查询、SCRAM、TLS、COPY、
> LISTEN/NOTIFY、SQL 游标、SQL 预处理语句、`pg_catalog`/`information_schema`
> 只读兼容视图、取消请求与优雅关闭；psql/psycopg2/SQLAlchemy/JDBC 已冒烟验证，
> `pg_regress` 适配子集通过（见 `docs/compatibility.md`）。

## 能力（M4）

- 存储：Fjall（纯 Rust LSM），revisioned 磁盘格式，目录独占锁，`kill -9` 后已提交事务可恢复。
- 类型：`UUID`、`ENUM`（`CREATE TYPE ... AS ENUM`）、`DOMAIN`（`CREATE DOMAIN`）、`JSONB`（规范化文本、`->`/`->>`/`@>`/`?`、常用 json 函数）、`BIGINT`、`DOUBLE PRECISION`、`NUMERIC(p,s)`、`TEXT`、`BOOLEAN`、`DATE`、`TIME`、
  `TIMESTAMP`、`TIMESTAMPTZ`、`INTERVAL`、`BYTEA`、`NULL`；`CAST` 与三值逻辑。
- `MERGE INTO ... USING ... ON ... WHEN MATCHED THEN UPDATE / WHEN NOT MATCHED THEN INSERT`。
- 分区表：`PARTITION BY RANGE/LIST`、`PARTITION OF ... FOR VALUES`、插入路由、父表并集读取、
  `TRUNCATE`/`DROP TABLE` 连带处理，元数据见 `pg_class.relkind='p'` 与 `pg_inherits`。
- 生成列：`GENERATED ALWAYS AS (expr) STORED`，写入时自动计算、显式写入返回 `428C9`。
- 物化视图：`CREATE MATERIALIZED VIEW ... AS SELECT`、`REFRESH MATERIALIZED VIEW`、
  `DROP MATERIALIZED VIEW`；元数据见 `pg_matviews` 与 `pg_class.relkind='m'`。
- 函数与触发器：`CREATE [OR REPLACE] FUNCTION ... RETURNS ... LANGUAGE sql|plpgsql AS $$ ... $$`
  （SQL 体或 PL/pgSQL 子集：`BEGIN/END`、`RETURN`、`IF/ELSIF/ELSE`、触发器内的 DML）、`DROP FUNCTION`；
  `CREATE TRIGGER ... BEFORE|AFTER INSERT|UPDATE|DELETE ... WHEN (NEW./OLD.) EXECUTE FUNCTION`、
  `DROP TRIGGER`。触发器只支持 `FOR EACH ROW`，BEFORE 只能放行或取消（不能改写行）。
- DML 扩展：`INSERT/UPDATE/DELETE ... RETURNING`、`INSERT ... ON CONFLICT DO NOTHING /
  DO UPDATE SET ... [WHERE ...]`（`excluded.col` 可用，复用 `UPDATE` 的完整校验）。
- SQL：`CREATE/DROP TABLE`、`TRUNCATE`、`CREATE/DROP [UNIQUE] INDEX`、`INSERT`、`SELECT`
  （`WHERE` / `ORDER BY` / `LIMIT` / `OFFSET` / `FOR UPDATE` / `FOR SHARE`）、`UPDATE`、`DELETE`、
  `BEGIN [ISOLATION LEVEL ...]`、`COMMIT`、`ROLLBACK`、`SAVEPOINT` / `ROLLBACK TO` / `RELEASE`、
  `EXPLAIN`、位置参数 `$1`。
- 约束：主键（含复合）、`NOT NULL`、`UNIQUE`（含复合）、`CHECK`。
- 行级安全：`ALTER TABLE ... ENABLE/DISABLE/FORCE ROW LEVEL SECURITY`、
  `CREATE POLICY ... [AS PERMISSIVE|RESTRICTIVE] [FOR ...] [TO ...] [USING (...)] [WITH CHECK (...)]`、
  `DROP POLICY`；`SELECT`/`UPDATE`/`DELETE` 按 `USING` 过滤，`INSERT`/`UPDATE` 按 `WITH CHECK` 校验；
  超级用户绕过，属主默认绕过（`FORCE` 后受约束）；策略信息见 `pg_policy` / `pg_policies`。
- 权限：`CREATE ROLE` / `DROP ROLE`、`GRANT`/`REVOKE` 表级 `SELECT/INSERT/UPDATE/DELETE/
  TRUNCATE/REFERENCES/TRIGGER`、`ALTER TABLE ... OWNER TO`；属主与超级用户（`dayudb`）隐含全部权限，
  越权返回 `42501`；服务端按启动包中的 `user` 判定身份，`pg_roles`/`pg_class.relowner`/
  `information_schema.table_privileges` 返回真实数据。
- 外键：列级 `REFERENCES`、表级 `FOREIGN KEY (...)`、`ALTER TABLE ADD CONSTRAINT ... FOREIGN KEY`；
  `ON DELETE`/`ON UPDATE` 支持 `NO ACTION`/`RESTRICT`/`CASCADE`/`SET NULL`/`SET DEFAULT`，
  子表写入校验（`23503`）、父表删改按动作传播、级联链在同一事务内完成；
  被引用表 `DROP TABLE` 需 `CASCADE`、`TRUNCATE` 直接拒绝（`0A000`）、删列/改名同步维护引用。
- Schema 演进：`ALTER TABLE ... RENAME TO`、`RENAME [COLUMN]`、`ADD [COLUMN]`、
  `DROP [COLUMN] [CASCADE]`、`ALTER COLUMN ... SET/DROP DEFAULT`、`SET/DROP NOT NULL`、
  `ADD CONSTRAINT ... UNIQUE/CHECK`、`DROP CONSTRAINT`。改名会同步重写行 key、索引定义与
  `CHECK`/`DEFAULT` 文本；`ADD COLUMN` 会回填默认值；结构变更整体在一个事务内，失败全回滚。
- 关系查询：`INNER/LEFT/RIGHT/FULL/CROSS JOIN`、`ON/USING`、表别名、多表 FROM、
  `COUNT/SUM/AVG/MIN/MAX`、`GROUP BY`、`HAVING`、`DISTINCT`、标量/`IN`/`EXISTS`/相关子查询、派生表、
  `UNION/INTERSECT/EXCEPT [ALL]`。
- 模式对象：`CREATE/DROP VIEW`、`CREATE/DROP SEQUENCE`、`nextval`/`currval`/`setval`、列 `DEFAULT`。
- 优化器：`ANALYZE` 采样统计（`null_frac`/`distinct`/min/max/MCV/等深直方图）、
  基于 MCV 与直方图的选择率、代价模型、代价化索引选择、`EXPLAIN` 估算、
  `EXPLAIN ANALYZE` 实际行数/耗时、会话级计划缓存（DDL/ANALYZE 失效）。
- 服务端：`dayudb-server`，pgwire v3 启动、trust 或 SCRAM-SHA-256 认证、简单查询、扩展查询
  （Parse/Bind/Describe/Execute/Sync/Close）、Describe 列元数据、文本/二进制格式码、
  portal `max_rows` 分批与 `PortalSuspended`、扩展查询错误后 Sync 恢复、SQLSTATE 错误、I/T/E 事务状态；
  提供 `pg_catalog`（`pg_class`/`pg_attribute`/`pg_index`/`pg_constraint`/`pg_database`/`pg_proc` 等）
  与 `information_schema`（`tables`/`columns`/`schemata`/`views`/`sequences` 等）只读兼容视图，
  psql `\d`/`\dt`/`\di`/`\dv`/`\dn`/`\l`/`\df` 可用。
- 索引：复合索引、`ASC`/`DESC`、唯一索引、规则化索引选择。
- 事务：`READ COMMITTED`（默认）、`REPEATABLE READ`、行级锁、死锁检测（`40P01`）、锁超时（`55P03`）。
- 服务端能力：TLS（rustls）、`COPY`（文本）、`LISTEN/NOTIFY`、SQL 游标、
  `PREPARE/EXECUTE/DEALLOCATE`、`SET/SHOW/RESET`、取消请求与优雅关闭。
- 接口：Rust 嵌入式 API；`dayudb` CLI（REPL + `-c` 非交互）。

M5 不承诺（本轮）：`ALTER COLUMN ... TYPE`、主键增删、列级权限、`WITH GRANT OPTION`、
`ALTER POLICY`、存储过程/触发器、
物化视图、分区、`JSONB`、`MERGE`、延迟约束（`DEFERRABLE`）与 `MATCH FULL`；
CSV/BINARY COPY、窗口函数/CTE 仍属后续里程碑；复制与分布式不做。

## 备份与监控

```bash
# 逻辑备份（在线，单读快照）
dayudb ./data --backup dump.sql
# 逻辑恢复（单事务，失败整体回滚）
dayudb ./data --restore dump.sql
# 变更日志（CDC）与当前 CSN
dayudb ./data --csn
dayudb ./data --changes --since 0 --limit 20
```

```sql
-- 当前连接与状态
SELECT pid, usename, state, query FROM pg_catalog.pg_stat_activity;
-- 表行数
SELECT relname, n_live_tup FROM pg_catalog.pg_stat_user_tables;
```

嵌入式 API：`dayudb::dump(&db)?` / `dayudb::restore(&db, &sql)?`；
CDC/PITR：`dayudb::changes(&db, since, limit)?`、`dayudb::current_csn(&db)?`、
`dayudb::apply_changes(&target, &entries)?`（物理基线 + 重放，见 `docs/operations.md`）。

## 构建与测试

```bash
cargo build --release
cargo test --workspace
./scripts/ci          # fmt + 依赖方向 + clippy + test + openspec 校验
./scripts/pg-regress  # 启动临时服务端并跑 pg_regress 适配子集
```

## 嵌入式使用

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

## 服务端

```bash
# trust 模式（默认，仅本地/可信网络）
cargo run -p dayudb-server -- --data ./data --listen 127.0.0.1:7890

# SCRAM-SHA-256 模式
cargo run -p dayudb-server -- --data ./data --listen 127.0.0.1:7890 \
  --user fish --password secret

psql "host=127.0.0.1 port=7890 user=test dbname=test" \
  -c "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT);" \
  -c "INSERT INTO t VALUES (1, 'fish');" \
  -c "SELECT * FROM t;"
```

未提供 `--password` 时为 trust 认证；提供后启用 SCRAM-SHA-256。
服务端支持 SIGINT/SIGTERM 停止接受新连接、关闭活跃连接并等待线程退出。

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
# 非交互：执行一条 SQL
dayudb ./data -c "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)"
dayudb ./data -c "INSERT INTO t VALUES (1, 'alice'), (2, NULL)"
dayudb ./data -c "SELECT id, name FROM t ORDER BY id"

# 交互式 REPL（\q 退出，\? 帮助）
dayudb ./data
```

非交互模式输出 TSV，NULL 显示为 `\N`；SQL 错误写 stderr 并以非零码退出。

## 设计文档

- `PLAN.md`：项目定位、能力矩阵与 M0–M7 里程碑。
- `openspec/changes/bootstrap-dayudb/`：M0 的 proposal / design / tasks / specs。
- `docs/architecture.md`：crate 分层与请求路径。
- `docs/storage-format.md`：key 布局与磁盘编码。
- `docs/compatibility.md`：客户端兼容性矩阵、已验证能力与已知差异。

## 许可

MIT OR Apache-2.0。
