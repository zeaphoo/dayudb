# 架构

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
- 长事务会钉住 LSM 快照，后续里程碑引入 `max_txn_age`。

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
- `REPEATABLE READ`：事务开始固定快照；提交前比较每个写键的 before-image 与最新值，变化返回 `40001`。
- `SERIALIZABLE`：M1 返回 `0A000`。
- `SAVEPOINT`：保存写缓冲与 before-image 快照；`ROLLBACK TO` 恢复，锁不释放。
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
- 计划缓存：会话级 SQL 文本缓存，DDL/ANALYZE 后清空。

## M4 服务端

- `dayudb-server` 使用标准库 `TcpListener` + 线程-连接模型；每连接一个 `Session`，
  共享 `Database` 与 `LockManager`。
- pgwire v3：SSLRequest 回复 `N`；Startup 后 trust 认证、ParameterStatus、BackendKeyData、ReadyForQuery。
- 简单查询按词法切分（引号/注释/美元引号），逐条执行并返回 RowDescription/DataRow/CommandComplete；错误返回 SQLSTATE。
- 扩展查询维护 statement/portal 映射，支持 Parse/Bind/Describe/Execute/Sync/Close；
  参数支持文本与常用二进制格式，Describe 返回真实列元数据，portal 支持 `max_rows` 分批。
- `ReadyForQuery` 状态来自 `Session::transaction_status()`（I/T/E）。
- Catalog 兼容视图由 `catalog_views` 模块按需从存储 Catalog 投影：`pg_class`、
  `pg_attribute`、`pg_index`、`pg_constraint`、`pg_database`、`pg_proc` 与
  `information_schema` 等；psql 元命令查询直接复用这些视图。
- COPY 使用 `CopyInResponse`/`CopyData`/`CopyDone` 与 `CopyOutResponse`；通知使用
  `NotificationResponse` 异步写入；TLS 使用 rustls，读线程解密后通过通道交给协议层。
- `CancelRequest` 通过 BackendKeyData 的 `(pid, secret)` 注册表关闭目标连接；
  SIGINT/SIGTERM 后关闭活跃连接并 join 线程。
