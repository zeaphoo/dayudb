# Design: m4e-server-features

## Context

M4 的协议核心、SCRAM、Catalog 已完成。剩余能力跨 SQL 层与连接层：
游标与预处理属于 Session 状态；COPY 与通知属于 pgwire 消息流；
TLS 与取消属于连接生命周期。

## Goals / Non-Goals

**Goals:**

- psql `COPY`、`LISTEN/NOTIFY`、`\d` 系列与事务内游标可用。
- SQLAlchemy / JDBC 元数据查询可执行。
- TLS 连接、TLS 下 SCRAM、TLS 下异步通知可用。
- Ctrl+C/终止连接可关闭目标连接；SIGTERM 可优雅退出。

**Non-Goals:**

- 不实现二进制 COPY、CSV COPY、逻辑复制、M5 权限/RLS。
- 取消键首版只关闭目标连接，不保证正在执行的算子立即中断。

## Decisions

### D1. 游标与 SQL 预处理

`Session` 增加 `prepared`、`cursors`、`settings` 三个映射。游标持有已经物化的
`QueryResult` 与读取位置，`FETCH` 按方向/数量切片；`COMMIT` 保留 `WITH HOLD`
游标，其它游标清理。SQL `EXECUTE` 的参数先用常量表达式求值，再递归执行保存的 AST。

### D2. COPY

简单查询中的 `COPY table [(cols)] FROM STDIN|TO STDOUT` 在服务端拦截：
- `FROM STDIN` 发送 `CopyInResponse`，逐行解析文本格式并复用 `INSERT` 路径。
- `TO STDOUT` 执行 SELECT，按文本格式发送 `CopyOutResponse`/`CopyData`/`CopyDone`。
首版只支持文本格式，`\N` 表示 NULL。

### D3. 通知

`NotifyHub` 保存 channel → 连接 writer 的注册表。每个连接使用 `WireWriter`
克隆写句柄；`LISTEN` 注册，`NOTIFY` 向所有监听者写 `NotificationResponse`。
TLS 连接使用独立读线程 + 共享 rustls 状态，避免阻塞异步通知写入。

### D4. TLS

`--tls-cert`/`--tls-key` 启用 rustls。SSLRequest 回复 `S` 后升级 TLS；
后续 Startup/SCRAM/查询都在 TLS 上执行。TLS writer 与 reader 共享
`ServerConnection`，reader 线程负责 `read_tls`/解密，writer 负责加密/写回。

### D5. 取消与关闭

`CancelRequest` 通过 `(pid, secret)` 查找目标连接并 `shutdown`，客户端立即感知取消。
主线程维护活跃连接与线程句柄；收到 SIGINT/SIGTERM 后停止 accept、关闭活跃 socket，
然后 join 线程。

## Risks / Trade-offs

- [COPY 每行走 INSERT] → 实现简单但吞吐有限；后续可批量化。
- [取消只关闭连接] → 长查询可能继续到下一次检查；后续增加执行器取消令牌。
- [TLS 读线程持有状态锁] → writer 在加密时短暂等待；已通过独立原始读避免空闲阻塞通知。
