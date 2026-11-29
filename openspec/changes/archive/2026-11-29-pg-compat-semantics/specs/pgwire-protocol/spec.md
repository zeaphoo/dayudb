# Spec Delta

## MODIFIED Requirements

### Requirement: 简单查询

`Query` 消息 SHALL 执行其中的 SQL；`SELECT` MUST 返回 RowDescription + DataRow + CommandComplete；
DDL/DML MUST 返回 CommandComplete，且 DML 标签包含受影响行数；多语句 MUST 按顺序执行，
且 MUST 处于同一个隐式事务中：任一条失败 MUST 回滚整个查询串，成功时 MUST 在发送
ReadyForQuery 之前提交。

#### Scenario: SELECT 返回行

- **WHEN** 客户端发送 `SELECT 1`
- **THEN** 返回一列一行，CommandComplete 为 `SELECT 1`

#### Scenario: INSERT 标签

- **WHEN** 执行插入两行的 `INSERT`
- **THEN** CommandComplete 为 `INSERT 0 2`

#### Scenario: 多语句

- **WHEN** 发送 `CREATE TABLE t (...); INSERT INTO t VALUES (1)`
- **THEN** 两条依次执行，各自返回 CommandComplete

#### Scenario: 多语句失败整体回滚

- **WHEN** 发送 `CREATE TABLE t (...); INSERT INTO t VALUES (1); SELECT * FROM missing`
- **THEN** 返回 `42P01`，且表 `t` 不存在（整串回滚）

### Requirement: 扩展查询

服务器 SHALL 支持 Parse / Bind / Describe / Execute / Sync / Close；
`Parse` MUST 保存 SQL 与参数类型，`Bind` MUST 保存参数与 portal，`Execute` MUST 执行；
`Sync` MUST 返回 ReadyForQuery；`Close` MUST 删除对应对象；未知 statement/portal MUST 返回错误。
从一个 `Parse` 到其 `Sync` MUST 构成一个隐式事务：周期内任一步失败 MUST 回滚该周期内的全部写入。

#### Scenario: Parse-Bind-Execute

- **WHEN** 客户端 Parse `SELECT $1`、Bind 参数 `42`、Execute
- **THEN** 返回一行值 42

#### Scenario: 命名对象与关闭

- **WHEN** 客户端 Parse 命名 statement、Execute 后 Close
- **THEN** 后续使用该名称返回错误

#### Scenario: Sync 恢复

- **WHEN** 扩展查询失败后客户端发送 Sync
- **THEN** 服务器返回 ReadyForQuery

#### Scenario: 周期内失败回滚

- **WHEN** 同一周期内先后执行两条 `INSERT`，第二条违反约束
- **THEN** 返回该约束错误，且两条 `INSERT` 都未生效

### Requirement: Describe 元数据

statement Describe SHALL 先返回 `ParameterDescription`，随后对返回结果集的语句返回
`RowDescription`，否则返回 `NoData`；portal Describe MUST 返回 `RowDescription` 或 `NoData`，
并记录该 portal 已被描述。Describe MUST NOT 执行语句，MUST NOT 产生副作用；
带 `RETURNING` 的 `INSERT`/`UPDATE`/`DELETE` MUST 返回其返回列的 `RowDescription`。

#### Scenario: SELECT 参数与列

- **WHEN** 客户端 Describe `SELECT $1`
- **THEN** `ParameterDescription` 包含一个参数，随后返回一列的 `RowDescription`

#### Scenario: 非 SELECT

- **WHEN** 客户端 Describe 不带 `RETURNING` 的 `INSERT`
- **THEN** 返回 `NoData`

#### Scenario: RETURNING 有列元数据

- **WHEN** 客户端 Describe `INSERT INTO t (id) VALUES ($1) RETURNING id`
- **THEN** 返回 `RowDescription`，包含列 `id`，而不是 `NoData`

#### Scenario: Describe 不执行语句

- **WHEN** 表上有 `DEFAULT nextval('s')`，客户端 Describe 该表的 `INSERT` 后查询序列
- **THEN** 序列未被推进

#### Scenario: portal 已描述

- **WHEN** 客户端先 Describe portal 再 Execute
- **THEN** Execute 不再重复返回 `RowDescription`

## ADDED Requirements

### Requirement: 参数类型推断

`Parse` 中客户端给出的参数类型为 `0`（unspecified）时，服务器 SHALL 按语句上下文推断参数类型，
并在 `ParameterDescription` 中返回推断出的 OID；`Bind` MUST 按该 OID 解析文本或二进制参数。
无法推断时 MUST 返回 `text`（OID `25`）。

#### Scenario: 按列类型推断

- **WHEN** 客户端 Parse `SELECT id FROM t WHERE id = $1` 且参数 OID 传 `0`（`id` 为 `BIGINT`）
- **THEN** `ParameterDescription` 返回 OID `20`

#### Scenario: 二进制参数可用

- **WHEN** 客户端按 OID `20` 以二进制格式绑定 8 字节整数
- **THEN** 查询按该整数匹配，不经过文本启发式

### Requirement: portal 生命周期

事务结束时服务器 MUST 销毁该事务内创建的 portal；对已销毁的 portal 执行 `Execute`
MUST 返回 SQLSTATE `26000`。

#### Scenario: 提交后 portal 失效

- **WHEN** 客户端在 `BEGIN` 后 Parse/Bind 命名 portal，`COMMIT` 后再 `Execute` 该 portal
- **THEN** 返回 `26000`，不返回陈旧结果

#### Scenario: 隐式周期结束后 portal 失效

- **WHEN** 自动提交模式下 Parse/Bind/Execute 一个 portal 并 `Sync`
- **THEN** 再次 `Execute` 该 portal 返回 `26000`

### Requirement: RowDescription 的发送时机

`RowDescription` MUST 只在响应 `Describe` 时发送；`Execute` MUST NOT 发送 `RowDescription`。
客户端未 `Describe` 时，`Execute` 只返回 `DataRow` 与 `CommandComplete`。

#### Scenario: Execute 不重复发送描述

- **WHEN** 客户端 Parse/Bind/Execute 且未 Describe
- **THEN** 响应中不含 `RowDescription`（`'T'`），只有数据行与命令完成

#### Scenario: Describe 提供描述

- **WHEN** 客户端 `Describe` statement 或 portal
- **THEN** 收到包含结果列的 `RowDescription`

### Requirement: 连接关闭与取消注册

收到 `Terminate` 后服务器 MUST 关闭该连接的 socket，客户端 MUST 能观察到 EOF；
`CancelRequest` 注册的资源 MUST 在连接结束时释放。

#### Scenario: Terminate 后客户端看到 EOF

- **WHEN** 客户端发送 `Terminate`
- **THEN** 服务端关闭 socket，客户端读到 EOF 而不是超时

#### Scenario: 连接结束释放注册

- **WHEN** 一个注册了 `BackendKeyData` 的连接正常结束
- **THEN** 取消注册表不再持有该连接的 socket
