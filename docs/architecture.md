# 架构

> 本文件描述**代码实际是什么**。容量承诺与兼容性边界见 `docs/compatibility.md`、
> `docs/sql-surface.md`、`docs/type-mapping.md`；ACID 契约见 `docs/acid.md`；规划见 `PLAN.md`。

## 目标

单机关系型数据库，嵌入式与服务端共用同一内核。M0 只实现最小闭环，但 crate 边界与磁盘格式
按长期目标设计，避免 M1 之后返工。

## Crate 分层

```
dayudb-cli ──────────────┐
                         ▼
                      dayudb（嵌入式 API / Session 装配）
                         │
                         ▼
                     dayudb-sql（lexer / parser / planner / executor）
                    ┌────┼───────────────┐
                    ▼    ▼               ▼
        dayudb-catalog  dayudb-storage  dayudb-encoding
                    │         │
                    └────► dayudb-storage
                              ▲
                    dayudb-storage-fjall（唯一生产后端）
```

依赖规则由 `scripts/check-deps` 校验：

- `dayudb-encoding`：不依赖任何内部 crate。
- `dayudb-storage`：只依赖 encoding，定义 `Engine` / `ReadTransaction` / `WriteTransaction`。
- `dayudb-storage-fjall`：唯一允许依赖 `fjall` 的 crate。
- `dayudb-catalog`：元数据模型与 KV 编解码，依赖 storage/encoding。
- `dayudb-sql`：SQL 前端与执行器，依赖 catalog/storage/encoding。
- `dayudb`：门面，装配引擎并暴露 `Database` / `Session`。
- `dayudb-cli`：二进制，只依赖门面与 CLI 库。

## 执行路径

1. `Database::open(path)` → `FjallEngine::open` → 打开 Fjall 数据库与 `data` keyspace。
2. `Database::connect()` → `Session::new(engine)`，会话持有可选显式事务。
3. `Session::execute(sql, params)`：
   - `parse`：lexer → AST；
   - `BEGIN/COMMIT/ROLLBACK`：管理会话级事务；
   - `SELECT`：显式事务内用写事务读取（读己之写），否则用只读快照；
   - 其他语句：显式事务内复用事务；否则自动开一个写事务、执行、提交。
4. DDL/DML 通过 `dayudb-catalog` 与 `dayudb-sql::exec` 写入 `data` keyspace；
   提交时 Fjall 原子落盘，`Durability::Sync` 下额外 `persist(SyncAll)`。

## 事务与并发

- M0 使用 Fjall 乐观事务（SSI）：提交冲突映射为 SQLSTATE `40001`。
- 显式事务内语句失败后会话进入 aborted 状态，除 `ROLLBACK` 外返回 `25P02`。
- 单进程内多会话可并发；数据目录由 Fjall lockfile 独占，第二个进程打开返回 `55006`。
- 长事务会钉住 LSM 快照；`max_txn_age` 在语句边界强制回滚超限事务（`25P03`）。
- 并发提交共享一次 `persist(SyncAll)`（组提交），提交延迟不再被逐个 fsync 串行化。

## 错误模型

库 crate 使用 `thiserror`，不出现 `anyhow`。SQL 错误携带 SQLSTATE 与可选位置；
存储/IO 错误保留 `source()`。CLI 只负责渲染，不在上层推断 SQLSTATE。

## 明确边界

- 不做分布式、Raft、复制。
- 不自研 LSM/B+Tree；Fjall 是唯一生产存储。
- 核心同步，只有未来的 server 边界引入 tokio。

## M1 事务与并发

M1 在存储抽象之上增加事务管理器与锁管理器：

- `BufferedTxn`：读取走快照 + 写缓冲覆盖（读己之写），提交时用一个 Fjall 写事务一次性应用。
- `READ COMMITTED`：每条语句刷新快照；写前获取排他行锁；等待后若发现行已变化返回 `40001`。
- `REPEATABLE READ`：事务开始固定快照；提交前（在 `COMMIT_LOCK` 临界区内）比较每个写键的
  before-image 与最新值，变化返回 `40001`。
- `SERIALIZABLE`：返回 `0A000`（见 `docs/acid.md` 第 7 节）。
- `SAVEPOINT`：保存写缓冲与 before-image 快照；`ROLLBACK TO` 恢复并清除 aborted 状态，锁不释放。
- **约束校验读最新已提交**：唯一/外键校验走 `WriteTransaction::get_latest`/`scan_latest`
  （`exec.rs` 的 `LatestRead` 适配器），不用事务快照；否则 `REPEATABLE READ` 下两个事务
  会各自基于旧快照通过检查，提交后出现重复唯一值或悬挂外键。
- **外键锁**：子行写入前对父行键加共享锁（`FOR KEY SHARE` 近似）；引用非主键列时退化为
  父表排他锁。父行 `DELETE`/`UPDATE` 持有排他行锁，两者因此串行化。
- `LockManager`：`(key)` 级共享/排他锁，条件变量等待，等待图 DFS 检测环并中止最年轻事务（`40P01`），
  超时返回 `55P03`。锁管理器由 `Database` 持有，所有会话共享。
- 索引维护与行写入在同一写缓冲中，提交时原子生效；回滚不会留下索引条目。

## M2 查询执行

- `exec.rs` 内部按 `FROM 构建 → WHERE → 聚合/分组 → 投影 → DISTINCT → ORDER BY → LIMIT` 执行。
- 关系以物化 `Relation { columns, rows, keys }` 表示；连接使用嵌套循环并保留行键，
  外连接用匹配标记补 NULL，`USING` 合并输出列。
- 聚合使用内存分组表；`COUNT/SUM/AVG/MIN/MAX` 与 NULL/空输入语义按 SQL 标准。
- 子查询在表达式内递归执行，相关子查询通过 `Env.outer` 逐层解析外层列；
  标量子查询 0 行返回 NULL、>1 行返回 `21000`。
- 集合运算按多重集计数实现 `UNION/INTERSECT/EXCEPT [ALL]`，列类型按数值/文本规则兼容。
- 视图存定义 SQL，查询时解析并作为派生表展开；递归视图返回 `42P17`。
- 序列状态存 `!seq/{name}`，`nextval` 使用独立写事务提交（回滚不回收），
  `currval` 保存在会话内；列默认值在 INSERT 时逐行求值。

## M3 优化器

- `ANALYZE` 扫描表并写入 `!cat/st/{table}`：表行数/字节 + 列级 null 比例、精确 distinct、min/max、平均宽度。
- 选择率：等值 `1/distinct`、范围按 min/max 线性插值、`AND/OR/NOT` 概率组合；缺失统计用默认值。
- 代价：顺序扫描、索引扫描、哈希/嵌套循环、聚合；索引与全表取最低代价。
- 访问路径：单表过滤可选择真实 `IndexScan`（索引前缀迭代 + 回表 + 残留过滤）。
- `EXPLAIN` 输出 `rows=`/`cost=`，无统计标注 `no stats`；`EXPLAIN ANALYZE` 执行 SELECT 并追加实际行数与耗时。
- 解析缓存：会话级 SQL 文本 → AST，上限 64 条，DDL/`ANALYZE` 后清空；**这不是计划缓存**
  （没有物理计划树、没有参数化），对应代码 `Session::cache`。

## M4 服务端

- `dayudb-server` 使用标准库 `TcpListener` + 线程-连接模型；每连接一个 `Session`，
  共享 `Database` 与 `LockManager`。
- pgwire v3：SSLRequest 回复 `N`；Startup 后 trust 认证、ParameterStatus、BackendKeyData、ReadyForQuery。
- 简单查询按词法切分（引号/注释/美元引号），逐条执行并返回 RowDescription/DataRow/CommandComplete；错误返回 SQLSTATE。
  整串是一个隐式事务（`Session::begin_implicit/commit_implicit/rollback_implicit`），
  串内 `BEGIN` 把隐式事务升级为显式；失败整串回滚。
- 扩展查询维护 statement/portal 映射，支持 Parse/Bind/Describe/Execute/Sync/Close；
  一个 `Parse`→`Sync` 周期是一个隐式事务，`Sync` 时提交或回滚。
  `Describe` 只从 Catalog 推断列（`describe_statement`），不执行语句，支持 `RETURNING`；
  `Parse` 在 OID 为 `0` 时按上下文推断参数类型（`infer_parameter_types`）。
  事务结束时清空 portal；语句保留到 `DEALLOCATE`。
  但结果集仍全量物化，见 `docs/compatibility.md` 4.2.1。
- `ReadyForQuery` 状态来自 `Session::transaction_status()`（I/T/E）。
- Catalog 兼容视图由 `catalog_views` 模块按需从存储 Catalog 投影：`pg_class`、
  `pg_attribute`、`pg_index`、`pg_constraint`、`pg_database`、`pg_proc` 与
  `information_schema` 等；psql 元命令查询直接复用这些视图。
- COPY 使用 `CopyInResponse`/`CopyData`/`CopyDone` 与 `CopyOutResponse`；通知使用
  `NotificationResponse` 异步写入；TLS 使用 rustls，读线程解密后通过通道交给协议层。
- `CancelRequest` 通过 BackendKeyData 的 `(pid, secret)` 注册表关闭目标连接；
  SIGINT/SIGTERM 后关闭活跃连接并 join 线程。

## M5 企业特性的实现要点

- 权限与 RLS 在 `exec.rs` 的扫描/写入路径上按会话身份求值；Catalog 里存角色、属主、
  表级 ACL 与策略表达式文本。
- 外键校验在写入路径内同步完成，级联在同一写事务里递归执行；父表删改靠扫描子表，
  子表外键列没有隐式反向索引。
- 用户函数与触发器：函数体以 SQL 文本存 Catalog，调用时解析执行；PL/pgSQL 是一个小的
  解释器（`BEGIN/END`、`RETURN`、`IF/ELSIF/ELSE`、DML），没有独立编译产物。
- 分区表：父表保存分区键与范围/列表边界，插入时路由到子表，读取时并集扫描父表；
  `pg_class.relkind='p'`、`pg_inherits` 由 `catalog_views` 投影。目前**没有分区裁剪**。
- 物化视图：`REFRESH` 重跑定义 SQL 并覆盖物化行前缀；没有增量刷新。
- 生成列：写入时求值后按普通列落盘；显式写入返回 `428C9`。
- `JSONB` 存规范化文本，`->`/`->>`/`@>`/`?` 在 `json.rs` 中按值解析；没有二进制 jsonb，
  也没有 GIN 索引。
- `ENUM`/`DOMAIN` 是 Catalog 对象，列的存储类型固定为 `TEXT`（见 `docs/type-mapping.md`）。

## M6 备份与运维

- 逻辑备份在单个读快照内遍历 Catalog 与行前缀，输出为 SQL；恢复在一个写事务内重放。
- 变更日志与数据同事务写入 `/ns/main/db/main/!chg/{csn}/{seq}`，原始 key/value；
  重放即按 CSN 顺序重新 `set`。没有日志清理与归档。
- 监控视图（`pg_stat_activity`、`pg_stat_user_tables`）来自进程内全局状态，重启清零。

## 执行器形态（决定性能边界）

- **混合形态**：简单单表查询走流式扫描；其余算子仍把中间结果物化成
  `Relation { columns, rows, keys }`。
  - 流式路径（`scan_table_rows`）：单表、无聚合/分组/`DISTINCT`/`ORDER BY`/行锁、
    非相关子查询。逐行读存储 + RLS + 过滤 + 投影，`LIMIT` 命中即停，`OFFSET` 逐行跳过。
  - 物化路径：连接、聚合、`DISTINCT`、`ORDER BY`、集合运算、子查询、`FOR UPDATE`。
- portal 分批：简单查询用 **keyset 分页**（上一批最后一行键）逐批读取，
  每批内存与 `max_rows` 相关；物化查询仍在第一批把结果算完再切片。
- 连接是嵌套循环；聚合是内存 `HashMap` 分组；`ORDER BY` 是全量排序；
  子查询随表达式逐行递归执行。
- 扫描：**主键等值**（过滤条件覆盖全部主键列）走一次键查找（`point_lookup_key`），
  `SELECT`/`UPDATE`/`DELETE` 共用；索引路径是前缀迭代 + 回表，只在单表过滤时按代价选择；
  物化路径的 `scan_rows` / `load_relation` 仍会把整表读进内存。
- 性能基线：`scripts/bench`（point/scan/insert/mixed），见 `tests/bench/README.md`。
- `Session::scan_rows()` 暴露最近一条语句读取的存储行数，便于诊断是否命中提前终止。
- 没有独立的计划器：`exec.rs` 里 `execute_select` 直接按
  `FROM → WHERE → 聚合/分组 → 投影 → DISTINCT → ORDER BY → LIMIT` 走一遍；
  `EXPLAIN` 输出的是对同一段逻辑的估算，不是可复用的物理计划树。
- `Session` 里的 `cache` 是 **AST 解析缓存**（key = 原始 SQL 文本，上限 64 条），
  不是计划缓存，也没有参数化与统计失效逻辑。

这意味着：无排序的简单查询内存与「返回行数」相关（`LIMIT` 可提前终止）；
排序/聚合/连接的内存仍与中间结果大小线性相关；大表 `COUNT(*)` 仍是全扫。
没有 spill、并行、向量化，PG 级别的分析型负载不在当前能力范围。

## 与 PostgreSQL 的架构差异

| 维度 | PostgreSQL | dayudb |
| --- | --- | --- |
| 存储 | 堆表 + 页 + buffer pool | Fjall LSM，key/value 前缀扫描 |
| 版本可见性 | `xmin`/`xmax` + 快照 | 事务写缓冲 + 提交冲突检测（无元组版本链） |
| 回收 | VACUUM / autovacuum | 无：靠 LSM compaction；长快照会钉住旧版本 |
| WAL | 物理日志 + 归档 | Fjall journal；变更日志是逻辑层附加物 |
| 进程模型 | 每连接一个后端进程 + 共享内存 | 单进程多线程，所有会话共享 `Database` |
| 执行 | 火山模型/向量化算子 + 并行 | 全物化 `Relation`，串行 |
| 系统目录 | 真表，可写 | 查询时投影的只读视图 |
| 扩展 | `CREATE EXTENSION` / FDW | 无扩展 ABI |
| 复制 | 物理/逻辑复制 | 不做 |

结论：`pg_catalog` 是**兼容投影**，不是系统目录；凡是依赖「读真实目录并反推出 DDL」的工具
（`pg_dump`、结构比对）都不在支持范围。
