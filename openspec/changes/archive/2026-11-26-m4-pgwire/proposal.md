# Proposal: m4-pgwire

## Why

M0–M3 只有嵌入式 API 与 CLI，无法被 psql、JDBC、ORM 连接。M4 交付 pgwire 服务端，
让现有生态工具能直接使用 dayudb，同时验证「同一 Session 内核 + 网络协议适配」的架构。

本 change 是 M4 的**协议核心**：启动握手、简单查询、扩展查询、错误与事务状态。
SCRAM/TLS、`COPY`、`pg_catalog` 完整兼容与 JDBC 驱动矩阵作为 M4b 后续 change。

## What Changes

- 新增 `dayudb-server` crate 与二进制：`dayudb-server --data <dir> --listen <addr>`。
- 实现 pgwire v3 启动流程：SSLRequest 拒绝（`N`）、StartupMessage、AuthenticationOk、
  ParameterStatus、BackendKeyData、ReadyForQuery。
- 实现 Simple Query：单条/多条 SQL、RowDescription、DataRow、CommandComplete、ErrorResponse。
- 实现 Extended Query 核心：Parse / Bind / Describe / Execute / Sync / Close；
  参数先按文本解析为 BIGINT/DOUBLE/TEXT。
- 错误映射为 pgwire `ErrorResponse`（SQLSTATE、message、position）。
- 线程-连接模型：共享 `Database` 与 `LockManager`，每连接一个 `Session`。
- 事务状态通过 `ReadyForQuery` 的 `I/T/E` 反映。

**明确不做（M4b）**：SCRAM/TLS、`COPY`、`pg_catalog`/`information_schema` 兼容视图、
psql `\d`/`\dt`、取消键、参数化二进制格式、预处理语句缓存、连接池、指标与限流。

## Capabilities

### New Capabilities

- `pgwire-protocol`：启动、认证、简单/扩展查询、错误、事务状态与终止。
- `server-runtime`：监听配置、并发连接、共享存储/锁、优雅关闭与错误处理。

### Modified Capabilities

无。现有 SQL/事务/存储规格不变。

## Impact

- 新依赖：`clap`（已有）、标准库 `TcpListener`/线程；不引入 tokio（M4b 再评估）。
- 新二进制 `dayudb-server`；嵌入式 API 与 CLI 行为不变。
- 连接并发写入沿用 M1 锁管理器与 Fjall 乐观事务；协议层只做编解码与 Session 调用。
- 生态验证范围：psql 可连接并执行 SELECT/DML/事务；JDBC 完整兼容留到 M4b。
