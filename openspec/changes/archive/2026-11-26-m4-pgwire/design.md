# Design: m4-pgwire

## Context

见 `proposal.md`。SQL 内核是同步的，Session 不可跨线程共享；网络层需要按连接隔离。
M4 用标准库线程 + 阻塞 socket，避免为协议核心引入 async 运行时；M4b 再评估 tokio。

## Goals / Non-Goals

**Goals:**

- psql 能连接、执行简单查询、看到正确错误与命令标签。
- 扩展查询支持 `Parse/Bind/Execute/Sync` 的最小闭环。
- 多连接并发读写不绕过锁管理器。

**Non-Goals:**

- SCRAM/TLS/COPY/pg_catalog/取消键/二进制参数。
- 高性能（线程-连接、无 epoll）。

## Decisions

### D1. 线程-连接模型

`TcpListener` 接受连接后 `thread::spawn`，每连接持有 `Database::connect()` 的 Session。
`Database`/`LockManager` 用 `Arc` 共享；会话 Drop 释放事务与锁。

备选：tokio + spawn_blocking。否决理由：协议核心用线程模型更小，M4b 迁移成本可控。

### D2. 消息编解码

手写 pgwire v3 编解码：1 字节类型 + 4 字节长度（含自身，不含类型）。读消息设上限
（默认 16 MiB）防止内存放大。所有整数大端。

### D3. 启动与认证

- 先读 4 字节长度 + 4 字节协议号；`80877103` 为 SSLRequest，回复 `N` 后继续读 Startup。
- `196608`（v3）接受；发送 AuthenticationOk(0)、若干 ParameterStatus
  （`server_version=16.0`、`client_encoding=UTF8`、`DateStyle=ISO`）、BackendKeyData、ReadyForQuery('I')。
- 认证为 trust；M4b 增加 SCRAM-SHA-256。

### D4. 简单查询

- `Q` 消息按 `;` 拆分（忽略空段；不处理复杂字符串内的分号，M4b 用 lexer 切分）。
- 每条执行：成功发 `RowDescription` + 每行 `DataRow` + `CommandComplete`；
  DDL/DML 只发 `CommandComplete`（tag 如 `INSERT 0 N`、`CREATE TABLE`）。
- 任一条失败发 `ErrorResponse` 并停止本批；最后统一 `ReadyForQuery`。

### D5. 扩展查询

- `Parse` 保存 SQL 到命名 statement（默认空名）；`Bind` 保存参数与 portal；
- `Describe` 对 statement 返回 `ParameterDescription` + `NoData`（M4 不推断结果列）；
- `Execute` 执行绑定 SQL，返回 `RowDescription`/`DataRow`/`CommandComplete` 或 `NoData`；
- `Sync` 发送 `ReadyForQuery`；`Close` 删除 statement/portal。
- 参数文本解析：整数→BIGINT，浮点→DOUBLE，其余→TEXT；`NULL` 长度 -1 → NULL。

### D6. 错误与状态

- SQL 错误：`S=ERROR`、`C=SQLSTATE`、`M=message`，有位置时附 `P`。
- 事务状态：无事务 `I`，显式事务内 `T`，aborted `E`；由 Session 暴露 `transaction_status()`。

### D7. 服务器生命周期

- 参数：`--data <dir>`、`--listen <addr>`（默认 `127.0.0.1:7890`）。
- SIGINT/SIGTERM 后停止 accept；已建立连接处理完当前消息后退出（M4 简单关闭）。

## Risks / Trade-offs

- [线程-连接不可扩展] → M4b 评估 tokio；当前先保证协议正确。
- [简单查询按 `;` 拆分不处理字符串] → 文档标注；M4b 用 lexer 切分。
- [`Describe` 返回 NoData] → 部分驱动可能不满意；psql 简单查询不受影响，M4b 补列元数据。
- [无 TLS/SCRAM] → 只用于本地/可信网络，文档明确。
