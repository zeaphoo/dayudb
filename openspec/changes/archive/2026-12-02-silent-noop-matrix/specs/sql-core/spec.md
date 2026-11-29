# Spec Delta

## ADDED Requirements

### Requirement: 语法选项必须实现或报错

解析器接受的每个有语义的选项 MUST 要么改变行为，要么返回明确 SQLSTATE，MUST NOT 被丢弃。
`REFRESH ... CONCURRENTLY`、`DECLARE ... BINARY CURSOR`、非默认 `COLLATE`、`EXPLAIN VERBOSE`、
`ANALYZE VERBOSE`、`CREATE SEQUENCE ... AS <type>`、`PREPARE name (types)` MUST 返回 `0A000`；
`DROP FUNCTION name(types)` 的签名 MAY 被忽略（无函数重载）。

无法支持的语法（`CREATE TABLE ... WITH (...)`、`CREATE UNLOGGED TABLE`、
`TRUNCATE ... RESTART IDENTITY`、`FOR UPDATE NOWAIT`、`SET TRANSACTION READ ONLY`）
MUST 返回 `42601`。

#### Scenario: 选项被丢弃

- **WHEN** 执行 `EXPLAIN VERBOSE SELECT 1` 或 `CREATE SEQUENCE s AS INTEGER`
- **THEN** 返回 SQLSTATE `0A000`，而不是静默成功

### Requirement: 启动参数必须校验

启动包中的 `options`、非 `false` 的 `replication`、非 UTF8 的 `client_encoding` MUST 在
握手阶段返回 `0A000`，且 MUST NOT 建立会话。

#### Scenario: 不支持的启动参数

- **WHEN** 客户端在启动包中发送 `options` 或 `replication=database`
- **THEN** 服务器返回 `0A000` 并关闭连接

#### Scenario: 非 UTF8 客户端编码

- **WHEN** 启动包声明 `client_encoding=LATIN1`
- **THEN** 服务器返回 `0A000`，不建立会话

#### Scenario: CONCURRENTLY

- **WHEN** 执行 `REFRESH MATERIALIZED VIEW CONCURRENTLY mv`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: BINARY 游标

- **WHEN** 执行 `DECLARE c BINARY CURSOR FOR SELECT 1`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: COLLATE

- **WHEN** 执行 `SELECT 1 COLLATE "de_DE"` 或在列定义中写非默认 `COLLATE`
- **THEN** 返回 SQLSTATE `0A000`；`COLLATE "C"`/`default` 可接受（与字节序行为一致）

#### Scenario: 序列类型与 PREPARE 类型列表

- **WHEN** 执行 `CREATE SEQUENCE s AS INTEGER` 或 `PREPARE p (INT) AS SELECT 1`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: 矩阵回归

- **WHEN** 运行 `scripts/check-silent` 与 `crates/dayudb/tests/silent_noop.rs`
- **THEN** 每个“接受但无效果”的入口都有断言；解析器新增丢弃选项会导致 CI 失败
