# Spec Delta

## ADDED Requirements

### Requirement: SET 参数白名单

`SET` SHALL 只接受白名单参数：未知参数 MUST 返回 `42704`，已知但未实现 MUST 返回 `0A000`，
只读参数 MUST 返回 `55P02`，取值非法 MUST 返回 `22023`。`SET` MUST NOT 对任何参数返回成功
而无效果。`SHOW name` 与 `RESET name` MUST 经过同一校验，未知参数返回 `42704`。

#### Scenario: 未知参数

- **WHEN** 执行 `SET no_such_param = 1`
- **THEN** 返回 SQLSTATE `42704`，会话参数不变

#### Scenario: 非法取值

- **WHEN** 执行 `SET statement_timeout = 'soon'` 或 `SET synchronous_commit = 'maybe'`
- **THEN** 返回 SQLSTATE `22023`

#### Scenario: 未知参数查询与重置

- **WHEN** 依次执行 `SHOW no_such_param`、`RESET no_such_param`
- **THEN** 两条语句都返回 SQLSTATE `42704`

### Requirement: 可存储参数

以下参数 MUST 被接受并保存，且 `SHOW` 返回规范化后的值：
`application_name`、`client_encoding`（仅 UTF8）、`DateStyle`（仅 ISO）、
`TimeZone`（仅 UTC）、`extra_float_digits`（-15..3）、`standard_conforming_strings`（仅 `on`）、
`search_path`（仅 `main`/`public`）、`default_transaction_isolation`（仅 `read committed`）。

#### Scenario: 接受并存储

- **WHEN** 执行 `SET application_name = 'migrator'` 后 `SHOW application_name`
- **THEN** 返回 `migrator`；`RESET application_name` 后 `SHOW` 返回空串

#### Scenario: 受限制的取值

- **WHEN** 执行 `SET client_encoding = 'LATIN1'` 或 `SET search_path = 'other'`
- **THEN** 分别返回 SQLSTATE `0A000` 与 `3F000`，原值不变

### Requirement: 只读与不支持参数

只读参数（`server_version`、`server_version_num`、`server_encoding`、`integer_datetimes`、
`IntervalStyle`、`is_superuser`、`max_identifier_length`、`session_authorization`）
MUST 返回 `55P02`；已知但不支持的参数（`work_mem`、`shared_buffers`、`jit`、`enable_*`、
`lock_timeout` 等）MUST 返回 `0A000`，且 MUST NOT 记录该值。

#### Scenario: 未实现参数

- **WHEN** 执行 `SET work_mem = '4MB'`
- **THEN** 返回 SQLSTATE `0A000`，不记录该值

#### Scenario: 只读参数

- **WHEN** 执行 `SET server_version = '15.0'`
- **THEN** 返回 SQLSTATE `55P02`

### Requirement: SET 的作用域

`SET [SESSION] name = value` SHALL 影响当前会话直到被重置或会话结束。
`SET LOCAL name = value` MUST 只在当前事务内生效，`COMMIT`/`ROLLBACK`/事务被强制回滚后
MUST 恢复原值。没有活跃事务时执行 `SET LOCAL` MUST 返回 SQLSTATE `25P01`；
通过简单/扩展协议执行时服务器总是开启隐式事务，因此 `SET LOCAL` 在该语句批次结束时回滚。
事务内的 `SET` 在 `ROLLBACK` 后 MUST 恢复为事务开始前的值。

#### Scenario: SET LOCAL 只影响当前事务

- **WHEN** 会话值为 `app`，事务内执行 `SET LOCAL application_name = 'tmp'` 并查询，随后 `COMMIT`
- **THEN** 事务内 `SHOW application_name` 返回 `tmp`，提交后返回 `app`

#### Scenario: 事务回滚撤销 SET

- **WHEN** 事务内执行 `SET application_name = 'tmp'` 后 `ROLLBACK`
- **THEN** `SHOW application_name` 恢复为事务前的值

#### Scenario: 无事务时 SET LOCAL

- **WHEN** 嵌入式会话（无隐式事务）执行 `SET LOCAL application_name = 'tmp'`
- **THEN** 返回 SQLSTATE `25P01`，会话值不变

#### Scenario: 协议下 SET LOCAL 不泄漏

- **WHEN** 通过简单查询执行 `SET LOCAL application_name = 'tmp'`，随后在同一连接查询 `SHOW application_name`
- **THEN** 第二次查询返回该批次之前的会话值

#### Scenario: RESET ALL

- **WHEN** 修改若干参数后执行 `RESET ALL`
- **THEN** 所有参数恢复为默认值，`SHOW ALL` 只包含白名单参数

### Requirement: synchronous_commit 生效

`synchronous_commit = on|local|remote_write|remote_apply` 时，事务提交 MUST 在返回
`COMMIT`/`CommandComplete` 前完成持久化（fsync）；`off` 时 MUST NOT 在该事务提交时 fsync。
`off` 的可见性语义为：进程崩溃可能丢失最近提交的事务，但数据库 MUST 保持可恢复且无部分写入。

#### Scenario: off 跳过持久化调用

- **WHEN** `SET synchronous_commit = off` 后提交一条 `INSERT`
- **THEN** 引擎的持久化调用计数不增加

#### Scenario: on 触发持久化

- **WHEN** `SET synchronous_commit = on`（或默认）后提交一条 `INSERT`
- **THEN** 引擎的持久化调用计数增加

### Requirement: statement_timeout 生效

`statement_timeout` SHALL 接受非负整数毫秒，或带 `ms`/`s` 后缀的时长；`0` 表示不限制。
超过时限的语句 MUST 以 SQLSTATE `57014` 中断，且 MUST NOT 返回部分结果。
显式事务内超时后，事务 MUST 进入 aborted 状态，后续语句返回 `25P02`。

#### Scenario: 长扫描超时

- **WHEN** `SET statement_timeout = 1` 后执行需要扫描大量行的连接查询
- **THEN** 返回 SQLSTATE `57014`，不返回结果集

#### Scenario: 超时后事务中止

- **WHEN** 显式事务内语句因超时返回 `57014`
- **THEN** 后续语句返回 SQLSTATE `25P02`，`ROLLBACK` 可结束事务

#### Scenario: 0 表示不限制

- **WHEN** `SET statement_timeout = 0` 后执行同样的长查询
- **THEN** 语句正常完成
