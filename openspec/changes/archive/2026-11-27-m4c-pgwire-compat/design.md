# Design: m4c-pgwire-compat

## Context

M4 的协议核心能在自测客户端上完成 Parse/Bind/Execute，但缺少 PostgreSQL 驱动依赖的
完成消息和 Describe 元数据。驱动通常先 Parse → Bind → Describe → Execute → Sync，
并在 Describe 阶段决定如何读取结果；当前实现永远返回 `NoData`，会破坏这一流程。

## Goals / Non-Goals

**Goals:**

- 标准驱动可以按 pgwire v3 的扩展查询顺序拿到完整响应。
- 支持文本与常用二进制参数/结果，支持 portal 分批读取。
- 错误后通过 Sync 恢复，不污染后续扩展查询。
- 简单查询不再被字符串或注释中的分号切断。

**Non-Goals:**

- 不实现 TLS、`COPY`、Catalog 兼容视图、`LISTEN/NOTIFY`、SQL 游标、取消键。
- 不改变 SQL 执行语义，也不引入 async 运行时。

## Decisions

### D1. 语句与 portal 状态

`PreparedStatement` 保存 SQL 与参数 OID；`Portal` 保存绑定后的 `Value`、参数/结果格式码、
是否已 Describe，以及缓存的执行结果与读取位置。`Execute` 首次执行后缓存结果，
后续按 `max_rows` 从 `position` 继续发送 DataRow。

### D2. Describe

- statement Describe：先发 `ParameterDescription`，再对 SELECT 发 `RowDescription`，否则 `NoData`。
- portal Describe：只发 `RowDescription` 或 `NoData`，并标记 portal 已描述，避免 Execute 重复发送。
- 列类型由 `Session::describe` 推断；statement Describe 使用 NULL 占位参数。

### D3. 格式码

`Bind` 的参数格式码允许 0（文本）或 1（二进制），可以是一个统一值或逐参数列表。
结果格式码同理。首版二进制覆盖 BIGINT、INT2/INT4、DOUBLE/FLOAT、TEXT、BOOLEAN、DATE、
TIME、TIMESTAMP/TIMESTAMPTZ、INTERVAL、BYTEA 与 NUMERIC。

### D4. 错误恢复

扩展查询任一步失败后发送 `ErrorResponse` 并进入错误状态；除 `Sync` / `Terminate`
外的消息全部丢弃。`Sync` 发送 `ReadyForQuery` 并清除错误状态。

### D5. 简单查询切分

按字节扫描单引号、双引号、行注释、可嵌套块注释与美元引号；只在引号/注释之外的分号处切分。
只含注释或空白的片段不执行；整批为空时返回 `EmptyQueryResponse`。

## Risks / Trade-offs

- [Describe 会执行一次只读查询] → 对含 `nextval` 的 SELECT 可能产生副作用；后续可增加
  纯元数据推断路径。
- [结果集仍全量物化] → `max_rows` 只是分批发送，不是流式执行；大结果集留到执行器演进。
- [二进制 NUMERIC 仅覆盖常见值] → NaN/Infinity 暂不支持，返回协议错误。
