# Spec Delta

## ADDED Requirements

### Requirement: 扩展查询完成消息

服务器 SHALL 在扩展查询成功时返回对应的完成消息：`Parse` MUST 返回 `ParseComplete`，
`Bind` MUST 返回 `BindComplete`，`Close` MUST 返回 `CloseComplete`。

#### Scenario: Parse 完成

- **WHEN** 客户端发送合法 `Parse`
- **THEN** 服务器返回 `ParseComplete`（`'1'`）

#### Scenario: Bind 完成

- **WHEN** 客户端绑定已存在的 statement
- **THEN** 服务器返回 `BindComplete`（`'2'`）

#### Scenario: Close 完成

- **WHEN** 客户端关闭 statement 或 portal
- **THEN** 服务器返回 `CloseComplete`（`'3'`）

### Requirement: Describe 元数据

statement Describe SHALL 先返回 `ParameterDescription`，随后对返回结果集的语句返回
`RowDescription`，否则返回 `NoData`；portal Describe MUST 返回 `RowDescription` 或 `NoData`，
并记录该 portal 已被描述。

#### Scenario: SELECT 参数与列

- **WHEN** 客户端 Describe `SELECT $1`
- **THEN** `ParameterDescription` 包含一个参数，随后返回一列的 `RowDescription`

#### Scenario: 非 SELECT

- **WHEN** 客户端 Describe `INSERT ...`
- **THEN** 返回 `NoData`

#### Scenario: portal 已描述

- **WHEN** 客户端先 Describe portal 再 Execute
- **THEN** Execute 不再重复返回 `RowDescription`

### Requirement: 格式码与 portal 分批

`Bind` SHALL 接受文本（0）与二进制（1）参数/结果格式码；`Execute` SHALL 解析 `max_rows`，
当结果集未读完时 MUST 返回 `PortalSuspended`，后续 `Execute` MUST 从上次位置继续。

#### Scenario: 二进制结果

- **WHEN** Bind 请求 BIGINT 列为二进制格式
- **THEN** DataRow 中该列是 8 字节大端整数，RowDescription 的格式码为 1

#### Scenario: 分批读取

- **WHEN** 3 行结果使用 `max_rows=2` 执行
- **THEN** 第一次返回 2 行与 `PortalSuspended`，第二次返回剩余 1 行与 `CommandComplete`

### Requirement: 扩展查询错误恢复

扩展查询任一步失败后，服务器 MUST 返回 `ErrorResponse` 并忽略后续消息直到 `Sync`；
收到 `Sync` 后 MUST 返回 `ReadyForQuery` 并恢复正常处理。

#### Scenario: 错误后忽略

- **WHEN** Bind 失败后客户端在 Sync 前发送 Parse
- **THEN** Parse 不产生 `ParseComplete`，直到 Sync 后才恢复

### Requirement: 简单查询词法切分

Simple Query SHALL 在单引号、双引号、行注释、块注释与美元引号之外的分号处切分；
空 SQL 或仅含注释的输入 MUST 返回 `EmptyQueryResponse`。

#### Scenario: 字符串中的分号

- **WHEN** 执行 `SELECT 'a;b'`
- **THEN** 只执行一条语句并返回 `a;b`

#### Scenario: 空查询

- **WHEN** 发送 `; -- comment`
- **THEN** 返回 `EmptyQueryResponse` 与 `ReadyForQuery`

### Requirement: 启动参数状态

启动阶段 SHALL 在现有 `server_version` / `client_encoding` / `DateStyle` 之外，
返回 `server_version_num`、`server_encoding`、`TimeZone`、`integer_datetimes`、
`standard_conforming_strings`、`IntervalStyle`、`is_superuser`、`session_authorization`
与 `application_name` 的 `ParameterStatus`。

#### Scenario: 驱动读取参数

- **WHEN** 客户端 Startup 携带 `application_name`
- **THEN** 服务器返回包含该值与 `standard_conforming_strings=on` 的 ParameterStatus
