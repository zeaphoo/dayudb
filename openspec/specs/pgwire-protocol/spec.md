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

### Requirement: 事务状态与终止

ReadyForQuery SHALL 报告事务状态：无事务 `I`、事务中 `T`、失败事务 `E`；
收到 Terminate MUST 关闭连接并释放会话与锁。

#### Scenario: 事务状态切换

- **WHEN** 执行 `BEGIN`、失败语句、`ROLLBACK`
- **THEN** ReadyForQuery 依次为 `T`、`E`、`I`

#### Scenario: 终止连接

- **WHEN** 客户端发送 Terminate
- **THEN** 服务器关闭 socket，事务回滚，锁释放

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

### Requirement: portal 增量读取

对支持流式读取的查询（单表、无聚合/分组/`DISTINCT`/`ORDER BY`/`LIMIT`/`OFFSET`），
`Execute` 携带 `max_rows > 0` 时服务器 MUST 只读取并返回至多 `max_rows` 行，
`PortalSuspended` 之后的下一次 `Execute` MUST 从中断处继续，MUST NOT 重复或遗漏行。
`CommandComplete` 的行数 MUST 是该 portal 已发送的总行数。

#### Scenario: 三批读取

- **WHEN** 表中有 5 行，`Execute max_rows=2` 连续三次
- **THEN** 前两次返回 2 行并 `PortalSuspended`，第三次返回 1 行与 `CommandComplete` `SELECT 5`

#### Scenario: 不支持流式的查询

- **WHEN** 查询包含 `ORDER BY` 并 `Execute max_rows=1`
- **THEN** 允许物化后分批，行为与之前一致

### Requirement: RowDescription 的声明类型

结果列来自表列时，`RowDescription` 的 type OID、typlen 与 typmod MUST 使用 Catalog 中
的声明类型：`int2`→`21`、`int4`→`23`、`int8`→`20`、`varchar(n)`→`1043` 且 typmod `n+4`、
`bpchar(n)`→`1042` 且 typmod `n+4`、`numeric(p,s)`→`1700` 且 typmod `((p<<16)|s)+4`、
`float4`→`700`。表达式结果没有声明类型时 MUST 沿用规范类型映射（整数表达式为 `int8`）。

二进制结果格式 MUST 与上报的 OID 一致：`int2` 为 2 字节、`int4` 与 `oid` 家族为 4 字节、
`float4` 为 4 字节；字符串类型为 UTF-8 文本。

#### Scenario: int4 与 int8

- **WHEN** 查询 `SELECT i, b FROM t`（`i INTEGER`、`b BIGINT`）
- **THEN** `RowDescription` 依次报 OID `23` 与 `20`

#### Scenario: 字符串与数值的 typmod

- **WHEN** 查询 `SELECT v, c, n FROM t`（`VARCHAR(5)`、`CHAR(3)`、`NUMERIC(10,2)`）
- **THEN** OID 为 `1043`/`1042`/`1700`，typmod 为 `9`/`7`/`655366`

#### Scenario: 二进制 int4

- **WHEN** 客户端以二进制格式读取 `INTEGER` 列
- **THEN** 每行该列的字节长度为 4，按大端 `i32` 解码后等于原值

#### Scenario: 表达式无声明类型

- **WHEN** 执行 `SELECT 1`
- **THEN** `RowDescription` 报 OID `20`（`int8`）

### Requirement: ErrorResponse 的扩展字段

`ErrorResponse` MUST 至少包含 `S`（severity）、`V`（severity 非本地化）、`C`（SQLSTATE）、
`M`（message）。当错误带有补充信息时 MUST 发送 `D`（detail）与 `H`（hint）；
当错误有语句位置时 MUST 发送 `P`，其值为**1-based 字符位置**（不是字节偏移）。

约束冲突 MUST 提供 `DETAIL`：
唯一/主键冲突为 `Key (col, ...)=(value, ...) already exists.`；
外键冲突为 `Key (col, ...)=(value, ...) is not present in table "parent".`；
非空冲突为 `Failing row contains (...).`。
类型不匹配（`42804`）MUST 提供
`HINT: You will need to rewrite or cast the expression.`。
不携带补充信息的错误 MUST NOT 发送空的 `D`/`H`。

#### Scenario: 唯一冲突的 DETAIL

- **WHEN** 表中已有 `id = 1`，再次插入 `id = 1`
- **THEN** `ErrorResponse` 的 `C` 为 `23505`，`D` 为 `Key (id)=(1) already exists.`

#### Scenario: 外键冲突的 DETAIL

- **WHEN** 插入的外键值在父表中不存在
- **THEN** `C` 为 `23503`，`D` 包含 `is not present in table "parent"`

#### Scenario: 类型不匹配的 HINT

- **WHEN** `INSERT INTO t(int_col) VALUES (TRUE)`
- **THEN** `C` 为 `42804`，`H` 为 `You will need to rewrite or cast the expression.`

#### Scenario: 语法错误的字符位置

- **WHEN** 执行包含多字节字符的非法语句（如 `SELECT '中' FRM t`）
- **THEN** `P` 是从 1 开始的字符下标，而不是字节偏移

#### Scenario: 无补充信息

- **WHEN** 执行未知参数 `SET no_such_param = 1`
- **THEN** `ErrorResponse` 不含 `D` 或 `H` 字段
