# dayudb（大鱼数据库）设计规划

通用关系型数据库引擎，纯 Rust 实现，**单机架构**。目标能力对标 PostgreSQL（SQL 标准、事务、优化器、生态兼容），
并在部分企业特性上参考 Oracle（`MERGE`、序列、`PL/SQL` 子集、行级安全）。

**两种部署形态，同一套内核：**

- **嵌入式**：作为 Rust 库链接进应用，进程内直接打开数据目录，无网络、无守护进程。
- **独立服务端**：`dayudb-server` 监听 pgwire 协议，`psql` / JDBC / ODBC / ORM 直接连接。

> 定位说明：这是一个长期工程。对标 PG/Oracle 是「能力目标」而非「短期承诺」，
> 下文用里程碑和验收标准来界定范围，不设虚假工期。
> **不做分布式、不做 Raft、不做复制**；所有能力都在单机内完成。

---

## 零、当前进度（按里程碑）

> 详细交付记录见 `openspec/changes/archive/`；每条能力都有对应的 spec 与测试。

| 里程碑 | 状态 | 已交付 | 仍缺 |
| --- | --- | --- | --- |
| M0 内核骨架 | ✅ | encoding、Engine trait、Fjall 适配器、Catalog、最小 DDL/DML、嵌入式 API | — |
| M1 SQL 核心 | ✅（除 SSI） | 完整类型、`CHECK`/复合约束、二级索引、索引选择、`EXPLAIN`、RC/RR、savepoint、行锁 | `SERIALIZABLE` 仍返回 `0A000`（未做 SSI） |
| M2 关系能力 | ✅ | join、子查询、聚合、集合运算、视图、序列 | — |
| M3 优化器 | ◐ 部分 | `ANALYZE` 采样统计（null_frac/distinct/min/max/MCV/等深直方图）、代价模型、索引选择、`EXPLAIN`/`EXPLAIN ANALYZE`、计划缓存 | 连接重排、`MergeJoin`、位图/仅索引扫描、`EXPLAIN (BUFFERS)`、扩展统计 |
| M4 服务端 | ✅ | pgwire v3 全量查询协议、SCRAM/TLS、`COPY`（文本）、游标、预处理语句、`LISTEN/NOTIFY`、取消、`pg_catalog`/`information_schema` | CSV/BINARY `COPY`、绝对意义上的查询中断 |
| M5 企业特性 | ◐ 部分 | schema 演进（`TRUNCATE`/`ALTER TABLE`）、外键与引用完整性、角色与表级权限、RLS、`RETURNING`/`ON CONFLICT`、`MERGE`、用户函数与 PL/pgSQL 子集、行级触发器、生成列、物化视图、`JSONB`（运算符与常用函数）、`UUID`/`ENUM`/`DOMAIN`、分区表（路由 + 元数据） | `JSONB` 路径索引（GIN）、`ARRAY`、`ARRAY`、`DECLARE`/循环/异常、分区裁剪 |
| M6 备份与运维 | ◐ 部分 | 逻辑备份/恢复（`dayudb --backup/--restore`）、`pg_stat_activity`、`pg_stat_user_tables`、变更日志 CDC（`--changes`/`--csn`）、PITR 重放 API（物理基线 + 按 CSN 截断） | 在线物理备份与 CLI 化 PITR、日志清理/归档、在线 DDL、审计日志、`pg_stat_statements` |
| M7 性能 | ❌ | — | 向量化 `Batch` 执行、并行扫描/连接/聚合、`work_mem` 落盘 spill、列存、TPC-C/TPC-H 基准与门禁 |

**下一步建议顺序**：

1. M5 剩余：分区表（路由 + 裁剪）→ `JSONB` 运算符与路径索引 → 新类型（`UUID`/`ARRAY`/`ENUM`/`DOMAIN`）→ PL/pgSQL 变量与循环。
2. M6 剩余：在线物理备份（quiesce/checkpoint）与 CLI 化 PITR；变更日志清理与归档；审计日志；在线 DDL。
3. M3 剩余：连接重排、`MergeJoin`、位图/仅索引扫描、`EXPLAIN (BUFFERS)`、扩展统计。
4. M7：`Batch` 向量化、并行扫描/连接/聚合、`work_mem` 落盘 spill、列存、TPC-C/TPC-H 基准与 CI 门禁。

---

## 一、总体架构

```
┌───────────────────────────┐   ┌──────────────────────────────────────────────┐
│  嵌入式 API (Rust)         │   │  独立服务端：pgwire v3 / TLS / SCRAM          │
│  Database / Session       │   │  psql · JDBC · ODBC · ORM                     │
└─────────────┬─────────────┘   └───────────────────────┬──────────────────────┘
              └──────────────────┬──────────────────────┘
                                 ▼
                    ┌─────────────────────────┐
                    │  Session / 会话状态      │  参数、权限、prepared statements、portal
                    ├─────────────────────────┤
                    │  SQL 前端               │  lexer → parser → AST → 语义分析
                    ├─────────────────────────┤
                    │  优化器                 │  逻辑计划 → 规则改写 → 代价估算 → 物理计划
                    ├─────────────────────────┤
                    │  执行器                 │  向量化算子、内存配额、落盘 spill
                    ├─────────────────────────┤
                    │  事务与并发控制          │  隔离级别、锁管理器、死锁检测、savepoint
                    ├─────────────────────────┤
                    │  Catalog 与统计信息      │  表/列/索引/视图/序列/权限/直方图
                    ├─────────────────────────┤
                    │  Storage Engine trait   │  Fjall（生产）/ Memory（测试）
                    ├─────────────────────────┤
                    │  持久化与日志            │  Fjall journal、变更日志（PITR/CDC）
                    └─────────────────────────┘
```

两条使用路径共用 `Session` 以下的全部代码：**服务端只是协议适配层**，嵌入式直接调用 `Session`。
这样 SQL 语义、事务行为、错误码在两种形态下完全一致。

核心约束：

- 库 crate 不使用 `anyhow`，错误用 `thiserror` 定义，并携带 SQLSTATE。
- 存储与执行核心保持**同步**；仅在 server 边界使用 tokio + `spawn_blocking`。
- SQL 层只依赖 `Engine` / `Transaction` 抽象，不直接接触 Fjall 类型。

---

## 二、工程结构（Cargo workspace）

```
dayudb/
├── Cargo.toml
├── PLAN.md
├── README.md
├── docs/
│   ├── architecture.md
│   ├── storage-format.md        # key 布局 + revisioned 编码
│   ├── sql-roadmap.md           # 语法/类型/函数覆盖矩阵
│   ├── compatibility.md         # PG 兼容性说明与差异清单
│   └── operations.md            # 配置、备份、监控、升级
├── crates/
│   ├── dayudb-encoding/         # 有序 key 编码 + revisioned value 编码
│   ├── dayudb-storage/          # Engine/Transaction trait、MVCC 语义适配、内存后端
│   ├── dayudb-storage-fjall/    # Fjall 适配器（唯一生产后端）
│   ├── dayudb-types/            # 类型系统、转换、排序规则、decimal
│   ├── dayudb-sql/              # lexer/parser/AST/语义分析/优化器
│   ├── dayudb-exec/             # 物理算子、表达式求值、内存与 spill
│   ├── dayudb-catalog/          # 元数据、统计信息、权限
│   ├── dayudb-txn/              # 隔离级别、锁管理、死锁检测、变更日志
│   ├── dayudb-server/           # pgwire、认证、TLS、会话管理
│   ├── dayudb-client/           # Rust 客户端（可选，走 pgwire）
│   └── dayudb-cli/              # bin: dayudb（REPL / 管理命令 / 备份恢复）
└── tests/
    ├── sqllogictest/            # SQL 金标回归
    ├── pg_regress/              # 适配 PostgreSQL 回归测试
    ├── crash/                   # 崩溃与恢复
    └── bench/                   # pgbench / TPC-C / TPC-H
```

先按 crate 边界划分，但不要过早拆太细：M0 可以只有 `encoding / storage / sql / cli`，
其余 crate 在对应里程碑引入。

---

## 三、存储层

### 3.1 决策：不自研 LSM / B+Tree

存储引擎是独立的一道难题（compaction、写放大、页管理、恢复、并发），成熟实现已经足够好，
本项目把工程预算投在 SQL、优化器、事务语义和服务端上。业界同样路线：TiKV → RocksDB，
CockroachDB → Pebble。

- 生产后端：**Fjall**，唯一默认，feature `backend-fjall`（默认开启）。
- 测试后端：`Memory`，仅用于单测与确定性测试，不对外承诺持久化。
- 不提供第二个生产 KV 后端，避免维护两套存储语义。

### 3.2 Fjall 的关键事实与约束

- 版本：**精确 pin `=3.1.13`**，升级只改适配器，并跑完整回归 + 崩溃测试。
- 纯 Rust：`#![deny(unsafe_code)]`；默认压缩 `lz4_flex`，无 C 依赖。
- 许可：MIT OR Apache-2.0，与本项目一致。
- 能力：LSM、keyspace（列族）、前缀/范围扫描 + 双向迭代、跨 keyspace 原子提交、
  快照、KV 分离（value log）、自定义 compaction filter。
- 事务：`SingleWriterTxDatabase`（写串行、无冲突）/ `OptimisticTxDatabase`（SSI，`Conflict` 可重试）。

必须处理的语义缺口：

1. **长快照钉住旧版本**：LSM 无法回收被快照引用的数据。必须设 `max_txn_age`、
   暴露 `active_snapshots` 指标，并对超时事务强制 abort（PG 的 `idle_in_transaction_session_timeout` 同类机制）。
2. **`commit()` ≠ 掉电安全**：默认 `PersistMode::Buffer`。`synchronous_commit=on` 时必须在提交批后
   `persist(PersistMode::SyncAll)`；`off` 时按 interval 刷。
3. **单写者**：`write_tx()` 持有全局写锁，写事务必须短。SQL 层读路径用 `read_tx`，
   写路径只包住真正修改的行，避免慢查询阻塞全库写入。
4. **落盘加密**：Fjall 不提供，M6 用文件系统级方案（LUKS/加密卷）或上层字段加密，不假装有 TDE。
5. **在线备份**：Fjall 无 checkpoint API。M6 用「逻辑备份（并行导出）+ 物理文件快照（短暂 quiesce）」
   两条路径，并写清楚一致性边界。

### 3.3 事务与隔离级别

Fjall 提供快照和原子提交，但 SQL 语义要我们自己定义和实现：

| 隔离级别 | 实现方式 |
| --- | --- |
| READ COMMITTED | 每条语句取新快照；写时按行加锁，避免丢失更新 |
| REPEATABLE READ / SNAPSHOT | 事务级快照，首语句取一次 |
| SERIALIZABLE | 在快照基础上做 SSI（读写集 + 危险结构检测），或使用 Fjall 乐观事务的冲突检测 |

- **锁管理器**：行级共享/排他锁，支持 `SELECT ... FOR UPDATE / FOR SHARE`、`LOCK TABLE`；
  等待图 + 超时做死锁检测，返回 SQLSTATE `40P01`。
- **写偏斜**：SNAPSHOT 下不阻止，SERIALIZABLE 下必须检测并 abort（`40001`）。
- **保存点**：`SAVEPOINT / ROLLBACK TO` 在事务层维护 undo 栈（KV 层无 savepoint 语义时用写缓冲实现）。
- **组提交**：服务端并发提交时，Datastore 层把多个已提交事务的持久化合并成一次
  `persist(SyncAll)`，等待者批量唤醒。否则每次 commit 一次 fsync，TPC-C 吞吐上不去。

### 3.4 Key 布局与编码

所有数据、索引、元数据都走同一套事务，key 必须有序、可前缀扫描、可版本迁移：

```
/ns/{ns}/db/{db}/!cat/tb/{table}                    表定义
/ns/{ns}/db/{db}/!cat/col/{table}/{col}             列定义
/ns/{ns}/db/{db}/!cat/idx/{index}                   索引定义
/ns/{ns}/db/{db}/!cat/stat/{table}/{col}            统计信息
/ns/{ns}/db/{db}/tb/{table}/id/{encoded_pk}         行数据
/ns/{ns}/db/{db}/ix/{index}/v/{encoded_val}/{pk}    二级索引
/ns/{ns}/db/{db}/!seq/{name}                        序列
/ns/{ns}/db/{db}/!chg/{csn}                        变更日志（PITR / CDC）
```

编码规则：

- **有序 key 编码**：整数符号位翻转后大端；浮点用 IEEE 位模式变换；字符串保留 UTF-8 字节序
  （需要语言排序时另存 collation sort key）；NULL 单独标记且排最前。
- **revisioned value 编码**：`magic("DY") | type_tag | version(u16) | payload`，
  解码按版本分派，保证升级可迁移；不依赖 Rust 结构体字段顺序。
- **行编码**：列 id 升序 + 长度前缀；大字段（TOAST 式）单独存放并留指针，避免行过大。
- **类型系统坚持 typed schema**：不做 schemaless；半结构化用显式 `JSONB` 列。

### 3.5 变更日志（PITR / CDC）

Fjall 的 journal 是物理 WAL，不提供逻辑变更流。需要在**同一事务内**写一条变更日志：

- 记录：commit CSN、事务边界、行级变更（insert/update/delete 的前后镜像）、DDL。
- 与数据同事务提交，保证「数据可见 ⇔ 日志存在」；CSN 单调递增。
- 用途：PITR（基础备份 + CSN 重放）、CDC、审计。
- 这是单机运维能力，不是分布式的准备：不做日志传输，也不对外的复制协议。

---

## 四、类型系统与 SQL 覆盖

### 4.1 类型

| 类别 | 类型 |
| --- | --- |
| 数值 | `SMALLINT` / `INTEGER` / `BIGINT`、`NUMERIC(p,s)`（任意精度 decimal）、`REAL` / `DOUBLE PRECISION` |
| 字符 | `TEXT` / `VARCHAR(n)` / `CHAR(n)`，UTF-8，支持 collation（可空） |
| 时间 | `DATE` / `TIME` / `TIMESTAMP` / `TIMESTAMPTZ` / `INTERVAL`，微秒精度 |
| 布尔 | `BOOLEAN`，三值逻辑 |
| 二进制 | `BYTEA` |
| 半结构化 | `JSON` / `JSONB`（JSONB 走二进制 + 路径索引） |
| 其他 | `UUID`、`ARRAY`、`ENUM`、`DOMAIN`（M5） |

要点：

- `NUMERIC` 用纯 Rust 任意精度 decimal，遵循 SQL 标准的精度/标度与舍入规则；
  这是 PG/Oracle 兼容的关键，不能用 f64 糊弄。
- 类型转换矩阵、隐式转换优先级必须文档化并有测试，避免「同一个查询在不同上下文结果不同」。
- `TIMESTAMPTZ` 内部存 UTC，显示按会话时区；`INTERVAL` 支持月/日/秒三段语义。

### 4.2 SQL 能力矩阵（按里程碑交付）

| 里程碑 | 语法/能力 |
| --- | --- |
| M1 | `CREATE/DROP TABLE`、`INSERT/SELECT/UPDATE/DELETE`、`WHERE`、`ORDER BY`、`LIMIT/OFFSET`、`NULL` 语义、主键/唯一/非空/检查约束、`BEGIN/COMMIT/ROLLBACK`、`SAVEPOINT` |
| M2 | 内/外/交叉连接、半连接、子查询（含相关子查询）、`GROUP BY/HAVING`、聚合、`UNION/INTERSECT/EXCEPT`、视图、序列、`EXPLAIN` |
| M3 | 窗口函数、CTE（含递归）、`LATERAL`、`MERGE`、`INSERT ... ON CONFLICT`、`RETURNING`、`EXPLAIN (ANALYZE, BUFFERS)` |
| M4 | 预处理语句、游标、`COPY`、`LISTEN/NOTIFY`、`pg_catalog` / `information_schema` 兼容视图、SQLSTATE 错误码 |
| M5 | 存储过程/函数（PL/pgSQL 子集 + PL/SQL 常用语法）、触发器、物化视图、分区表、行级安全、角色与权限、生成列、`JSONB` 运算符与路径索引 |
| M6 | 物理备份与 PITR、在线 DDL、监控视图、审计 |
| M7 | 向量化执行、并行扫描/连接/聚合、列存扩展（可选） |

函数库按 PG 命名优先：字符串、日期时间、聚合、窗口、JSON、数组、数学、哈希、加密摘要（`sha256` 等）。

---

## 五、优化器与执行器

### 5.1 优化器

阶段：**解析 → 语义分析（绑定/类型检查/权限）→ 逻辑计划 → 规则改写 → 代价优化 → 物理计划**。

- **统计信息**：`ANALYZE` 采样，列级 `null_frac`、`n_distinct`、MCV、等深直方图；
  表级行数、页数、平均行宽。统计信息本身存 Catalog，可导出/导入。
- **代价模型**：`seq_page_cost` / `random_page_cost` / `cpu_tuple_cost` / `cpu_index_tuple_cost` /
  `cpu_operator_cost` 可配置（沿用 PG 参数名，便于迁移调优经验）。
- **访问路径**：顺序扫描、索引扫描、仅索引扫描、位图扫描、主键点查。
- **连接**：嵌套循环、哈希连接、归并连接；连接顺序用 DP（≤ 12 表）或贪心/遗传（更多表）。
- **改写规则**：谓词下推、投影裁剪、常量折叠、外连接转内连接、子查询去相关、
  `IN` 转半连接、`DISTINCT` 消除、`LIMIT` 下推、分区裁剪。
- **计划缓存**：按规范化 SQL + 参数类型缓存；DDL/统计信息变化时失效。
- **可解释性**：`EXPLAIN` 输出树形计划、估算行数/代价；`EXPLAIN ANALYZE` 输出实际行数、
  每算子耗时、缓冲区命中；这是优化器可调试的前提。

### 5.2 执行器

- **向量化**：算子间传 `Batch`（1024~2048 行），减少虚调用与分配；表达式编译成列式求值。
- **算子**：Scan / Filter / Project / Sort / Limit / HashAgg / HashJoin / MergeJoin / NestedLoop /
  Window / SetOp / Insert / Update / Delete / DDL。
- **内存管理**：每查询 `work_mem` 配额，排序/哈希聚合/哈希连接超限落盘（外部排序、分区哈希）；
  内存记账到会话级，防止一个大查询拖垮实例。
- **并行**（M7）：并行顺序扫描、并行哈希连接、并行聚合；先做进程内线程池，保持语义不变。
- **游标与流式**：`DECLARE CURSOR`、portal 分批取，避免大结果集全量物化。

---

## 六、服务端与兼容性

### 6.1 pgwire 协议

- 协议版本 3：Startup、Simple Query、Extended Query（Parse/Bind/Describe/Execute/Sync）、
  CopyIn/CopyOut、CancelRequest、Terminate。
- 认证：SCRAM-SHA-256（默认）、可选 md5 兼容；TLS 用 `rustls`。
- 会话：`search_path`、时区、`application_name`、statement/portal 生命周期、通知与警告。
- 错误：完整 SQLSTATE、`DETAIL` / `HINT` / `POSITION`，psql 与驱动能正确展示。
- 取消：查询取消令牌 + 执行器检查点，避免「取消不生效」。

### 6.2 兼容性目标

| 目标 | 验收 |
| --- | --- |
| psql | `\d`、`\l`、`\dt`、`\df`、`\timing`、`COPY` 正常 |
| JDBC / psycopg / SQLAlchemy | 连接、元数据查询、事务、预处理语句通过 |
| PG 回归测试子集 | M4 起持续跑适配后的 `pg_regress`，差异记录在 `docs/compatibility.md` |
| Oracle 风格 | `MERGE`、序列、`ROWNUM`、`NVL`、`(+)` 外连接（M5 评估） |

不承诺 100% Oracle 兼容；目标是「常用语法 + 明确差异清单」。

### 6.3 嵌入式 API

```rust
let db = dayudb::Database::open("path/to/data")?;
let mut conn = db.connect()?;                 // 会话隔离，Send + Sync
conn.execute("CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT NOT NULL)")?;
let tx = conn.transaction()?;                 // 默认 READ COMMITTED
tx.execute("INSERT INTO t VALUES ($1, $2)", &[1i64.into(), "fish".into()])?;
tx.commit()?;
for row in conn.query("SELECT * FROM t WHERE id = $1", &[1i64.into()])? { /* ... */ }
```

嵌入式与服务端共用同一 `Session`，区别只在连接来源；同一数据目录只允许一个进程打开（文件锁）。

---

## 七、运维、安全与可观测性

- **配置**：文件 + 环境变量 + `SET` 会话参数；参数命名尽量贴近 PG（`shared_buffers`、
  `work_mem`、`synchronous_commit`、`statement_timeout` 等）。
- **认证与权限**：角色、`GRANT/REVOKE`、schema 级/表级/列级权限、行级安全（M5）。
- **监控**：Prometheus 指标、`pg_stat_activity` / `pg_stat_statements` 兼容视图、慢查询日志、
  `EXPLAIN (ANALYZE, BUFFERS)`。
- **备份恢复**：`dayudb backup/restore`，逻辑备份 + 物理快照；PITR 基于逻辑日志 + 基础备份（M6）。
- **升级**：revisioned 编码 + 版本化 Catalog；支持 N-1 读、启动时自动迁移、失败可回滚。
- **日志**：`tracing` 结构化日志，可按 session/query id 关联；错误日志带 SQLSTATE。

---

## 八、测试与质量

- **单元测试**：类型转换、编码 round-trip、表达式求值、成本模型、编码器/解码器。
- **SQL 金标**：`sqllogictest` 风格用例，逐里程碑累积；覆盖 NULL、类型边界、事务、错误码。
- **PG 回归测试**：适配 `pg_regress` 用例，作为兼容性守门员（M4 起）。
- **差分测试**：随机 SQL 生成器，在 dayudb 与 PostgreSQL 上跑同一查询，比较结果集/错误码。
- **优化器等价性**：同一逻辑计划的不同物理实现（开关 hint）必须产出相同结果。
- **崩溃恢复**：随机 `kill -9`、截断 WAL/journal、磁盘满、只读文件系统；验证重启后可恢复且不丢已提交事务。
- **并发**：随机事务调度压力测试，验证隔离级别不变量（无脏读、无丢失更新、串行化异常检测）。
- **模糊测试**：parser、优化器、pgwire 解码。
- **性能**：`pgbench`（OLTP）、TPC-C（HammerDB）、TPC-H（分析）、sysbench；
  固定硬件与 PG 同机对比，记录 QPS/延迟/资源占用，回归门禁设在 ±10%。
- **CI**：`fmt`、`clippy -D warnings`、`test`（debug + release）、多后端矩阵（memory / fjall）、
  编码兼容测试、崩溃测试抽样。

---

## 九、里程碑与验收标准

> 顺序即依赖关系；每个里程碑都必须满足「可持续运行 + 可恢复 + 有测试」才进入下一个。

| 里程碑 | 范围 | 验收 |
| --- | --- | --- |
| **M0 内核骨架** | workspace、encoding、Engine trait、Fjall 适配器、Catalog 自举、最小 DDL/DML、嵌入式 API | 重启后数据可读；kill -9 不丢已提交数据；编码迁移测试通过 |
| **M1 SQL 核心** | 完整类型（`NUMERIC`/日期时间/`BYTEA`）、`CHECK` 与复合约束、二级索引、规则化索引选择、`EXPLAIN`、RC/RR、savepoint、行锁 | sqllogictest 通过；TPC-B 简化版跑通；并发写不丢更新 |
| **M2 关系能力** | join、子查询、聚合、集合运算、视图、序列 | TPC-H 22 条查询中 ≥ 10 条正确执行；计划可解释 |
| **M3 优化器** | 统计信息、代价模型、连接重排、谓词/投影下推、计划缓存、`EXPLAIN ANALYZE` | 与 PG 在 TPC-H 子集上执行时间差距 ≤ 3×；计划稳定性测试 |
| **M4 服务端** | pgwire 全协议、SCRAM/TLS、`COPY`、预处理语句、Catalog 兼容视图、SQLSTATE | psql / JDBC / psycopg / SQLAlchemy 连接与元数据可用；pg_regress 子集通过 |
| **M5 企业特性** | 过程语言、触发器、物化视图、分区、RLS、权限、`JSONB`、`MERGE` | 复杂业务 schema 可迁移；权限与 RLS 测试通过 |
| **M6 备份与运维** | 物理备份、PITR、在线 DDL、监控与审计 | PITR 恢复到任意时间点；在线 DDL 不阻塞读写 |
| **M7 性能** | 向量化、并行执行、内存与 IO 调优、列存扩展（可选） | TPC-C 吞吐达到同机 PG 的 ≥ 50%；P99 延迟不劣于 2× |

性能基准只在**同机、同数据、同并发**下与 PostgreSQL 对比，结果与配置一起进仓库，
避免「README 性能学」。

---

## 十、明确的非目标

- 多模型（文档 / 图 / 时序）：只做关系型，半结构化用 `JSONB`。
- 分布式与复制：不做 Raft、不做主从/多主、不做跨节点事务；本项目只做单机。
- Oracle 100% 兼容、PL/SQL 完整实现：只做常用子集，差异写进文档。
- 浏览器 / WASM 运行：不作为目标。
- 自研存储引擎：明确不做，存储层只维护 Fjall 一个生产后端。

---

## 十一、关键工程原则

1. **语义先于性能**：隔离级别、NULL、类型转换、错误码先定死并测试，再谈优化。
2. **单一代码路径**：嵌入式与服务端共用 Session/执行器，禁止出现「服务端专用语义」。
3. **磁盘格式第一天版本化**：revisioned 头 + key 布局先定，避免全库迁移。
4. **优化器可观测**：没有 `EXPLAIN ANALYZE` 的优化器等于不可维护。
5. **每个里程碑都能恢复**：崩溃测试、备份恢复是准入条件，不是收尾工作。
6. **依赖收敛**：生产依赖尽量少且锁定版本；Fjall 是唯一存储依赖，升级需过回归门禁。
7. **兼容性用数据说话**：pg_regress 通过率、驱动兼容矩阵、TPC 对比结果进 CI 报告。
8. **文档与代码同仓**：语法覆盖、类型转换、隔离级别、错误码、差异清单必须可查。

---

## 十二、参考

- PostgreSQL 文档与源码（优化器、MVCC、pgwire、`pg_catalog`）——兼容性与语义的主要参照。
- Oracle Database SQL 参考（`MERGE`、序列、`NVL`、`ROWNUM`）——企业语法子集参考。
- CMU 15-445 / 15-721（执行器、MVCC、优化器）、Cascades 优化器论文、SSI 论文。
- Fjall 文档与源码（事务、快照、持久化模式、keyspace 语义）。
- SQL:2016 标准、`sqllogictest`、PG 回归测试集。
