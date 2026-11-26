# pgwire-protocol Specification

## Purpose
定义 dayudb 对 PostgreSQL 线协议 v3 的兼容行为：连接建立、认证、简单与扩展查询、
错误返回、事务状态与连接终止。

## Requirements

### Requirement: 启动与 SSL 拒绝

服务器 SHALL 接受 pgwire v3 StartupMessage；收到 SSLRequest（协议号 `80877103`）MUST 回复单字节
`N` 并继续读取 StartupMessage；不支持的协议版本 MUST 返回 ErrorResponse 并关闭连接。

#### Scenario: SSLRequest 被拒绝

- **WHEN** 客户端发送 SSLRequest
- **THEN** 服务器回复 `N`，随后可继续 Startup 流程

#### Scenario: v3 启动成功

- **WHEN** 客户端发送 v3 StartupMessage
- **THEN** 服务器返回 AuthenticationOk、ParameterStatus、BackendKeyData 与 ReadyForQuery('I')

#### Scenario: 不支持版本

- **WHEN** 客户端发送 v2 协议号
- **THEN** 服务器返回错误并关闭连接

### Requirement: 信任认证与会话参数

M4 认证 SHALL 为 trust：启动后直接发送 AuthenticationOk；MUST 至少发送
`server_version`、`client_encoding`、`DateStyle` 三个 ParameterStatus。

#### Scenario: 无密码连接

- **WHEN** 客户端 Startup 未提供密码
- **THEN** 连接成功并进入 ReadyForQuery('I')

#### Scenario: 参数可见

- **WHEN** 客户端读取 ParameterStatus
- **THEN** 包含 `server_version`、`client_encoding` 与 `DateStyle`

### Requirement: 简单查询

`Query` 消息 SHALL 执行其中的 SQL；`SELECT` MUST 返回 RowDescription + DataRow + CommandComplete；
DDL/DML MUST 返回 CommandComplete，且 DML 标签包含受影响行数；多语句 MUST 按顺序执行。

#### Scenario: SELECT 返回行

- **WHEN** 客户端发送 `SELECT 1`
- **THEN** 返回一列一行，CommandComplete 为 `SELECT 1`

#### Scenario: INSERT 标签

- **WHEN** 执行插入两行的 `INSERT`
- **THEN** CommandComplete 为 `INSERT 0 2`

#### Scenario: 多语句

- **WHEN** 发送 `CREATE TABLE t (...); INSERT INTO t VALUES (1)`
- **THEN** 两条依次执行，各自返回 CommandComplete

### Requirement: 错误返回

SQL 或协议错误 SHALL 返回 ErrorResponse，包含 `S=ERROR`、`C=SQLSTATE`、`M=message`；
有位置信息时 MUST 包含 `P`；错误后服务器 MUST 发送 ReadyForQuery 并保持连接可用。

#### Scenario: SQL 错误

- **WHEN** 执行 `SELECT * FROM missing`
- **THEN** 返回 ErrorResponse，SQLSTATE 为 `42P01`，随后 ReadyForQuery

#### Scenario: 连接可继续

- **WHEN** 一条 SQL 失败后客户端再发送 `SELECT 1`
- **THEN** 第二次查询正常返回

### Requirement: 扩展查询

服务器 SHALL 支持 Parse / Bind / Describe / Execute / Sync / Close；
`Parse` MUST 保存 SQL 与参数类型，`Bind` MUST 保存参数与 portal，`Execute` MUST 执行；
`Sync` MUST 返回 ReadyForQuery；`Close` MUST 删除对应对象；未知 statement/portal MUST 返回错误。

#### Scenario: Parse-Bind-Execute

- **WHEN** 客户端 Parse `SELECT $1`、Bind 参数 `42`、Execute
- **THEN** 返回一行值 42

#### Scenario: 命名对象与关闭

- **WHEN** 客户端 Parse 命名 statement、Execute 后 Close
- **THEN** 后续使用该名称返回错误

#### Scenario: Sync 恢复

- **WHEN** 扩展查询失败后客户端发送 Sync
- **THEN** 服务器返回 ReadyForQuery

### Requirement: 事务状态与终止

ReadyForQuery SHALL 报告事务状态：无事务 `I`、事务中 `T`、失败事务 `E`；
收到 Terminate MUST 关闭连接并释放会话与锁。

#### Scenario: 事务状态切换

- **WHEN** 执行 `BEGIN`、失败语句、`ROLLBACK`
- **THEN** ReadyForQuery 依次为 `T`、`E`、`I`

#### Scenario: 终止连接

- **WHEN** 客户端发送 Terminate
- **THEN** 服务器关闭 socket，事务回滚，锁释放
