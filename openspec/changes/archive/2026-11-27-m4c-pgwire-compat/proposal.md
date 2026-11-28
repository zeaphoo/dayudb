# Proposal: m4c-pgwire-compat

## Why

M4 的归档 change（`m4-pgwire` / `m4b-scram`）只覆盖协议核心与 SCRAM。当前服务端
缺少扩展查询的完成消息、真实 Describe 元数据、portal 分批执行和二进制格式支持，
psql 之外的 JDBC / psycopg / SQLAlchemy 等标准驱动无法可靠工作。

本 change 先补齐 M4 的**协议正确性**，不把 TLS、`COPY`、Catalog 视图等更大范围
混在一起；那些能力另立 change。

## What Changes

- 扩展查询补齐 `ParseComplete` / `BindComplete` / `CloseComplete`。
- `Describe` 返回真实 `ParameterDescription`，并对 SELECT 返回 `RowDescription`，
  非 SELECT 返回 `NoData`。
- `Bind` 解析参数/结果格式码，支持文本与常用二进制类型。
- `Execute` 解析 `max_rows`，支持 `PortalSuspended` 与重复执行。
- 扩展查询错误后忽略后续消息直到 `Sync`，恢复连接。
- 简单查询按词法切分（引号、注释、美元引号），空查询返回 `EmptyQueryResponse`。
- 启动阶段补充驱动常用 `ParameterStatus`，并传递 `application_name`。
- 增加协议级集成测试，覆盖上述消息序列。

**明确不做（后续 change）**：TLS、`COPY`、完整 `pg_catalog` / `information_schema`、
`LISTEN/NOTIFY`、SQL 游标、取消键、`pg_regress` 与外部驱动矩阵。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `pgwire-protocol`：扩展查询消息完整性、Describe 元数据、格式码与 portal 分批、
  错误恢复、词法切分与启动参数状态。

## Impact

- `dayudb-server` 前端消息处理从最小闭环改为更完整的扩展查询状态机。
- `dayudb` 门面新增公开的参数解析辅助函数，供服务端按 OID 解析文本参数。
- 不改变 SQL 内核、存储格式或现有嵌入式 API。
