# audit-log Specification

## Purpose
定义审计事件的采集模式（off/ddl/all）、失败必记、只追加存储与 SHA-256 哈希链，以及按时间查询、清理与链校验的语义。

## Requirements

### Requirement: 审计事件采集

服务器 SHALL 支持 `off`、`ddl`、`all` 三种审计模式。`ddl` 模式 MUST 记录 DDL、`GRANT`/`REVOKE`、
角色与管理语句，以及任何执行失败的语句（含 `42501`）；`all` 模式 MUST 记录所有语句；
`off` 模式 MUST NOT 记录。每条事件 MUST 包含时间、用户、会话 pid、动作类别、语句文本、
SQLSTATE（失败时）、影响行数与耗时。语句参数值与 `COPY` 数据 MUST NOT 记录。

失败事件 MUST 在失败事务之外持久化，事务回滚 MUST NOT 丢失该事件。

#### Scenario: DDL 模式只记管理操作

- **WHEN** `audit=ddl`，依次执行 `CREATE TABLE`、`INSERT`、`GRANT`
- **THEN** 审计日志包含 `CREATE TABLE` 与 `GRANT`，不包含 `INSERT`

#### Scenario: 失败必记

- **WHEN** 角色 `alice` 无权建表并执行 `CREATE TABLE`
- **THEN** 审计日志包含一条 SQLSTATE 为 `42501` 的事件

#### Scenario: all 模式

- **WHEN** `audit=all`，执行 `INSERT`
- **THEN** 审计日志包含该语句及影响行数

### Requirement: 审计存储与哈希链

审计事件 MUST 追加写入 `/ns/main/db/main/!audit/{ts_micros}/{seq}`，MUST NOT 进入变更日志
（CDC）或逻辑备份。每条事件 MUST 携带上一条事件的哈希与自身哈希（SHA-256）；
`verify_audit` MUST 按顺序校验链的完整性。

清理旧事件 MUST 仅删除时间早于给定时点的事件，并把最后一条被删事件的哈希记录为锚点；
清理后 `verify_audit` MUST 仍然通过。

#### Scenario: 链校验

- **WHEN** 写入若干事件后执行 `verify_audit`
- **THEN** 返回有效，事件数正确

#### Scenario: 清理后仍可校验

- **WHEN** 清理掉较早的事件后再执行 `verify_audit`
- **THEN** 返回有效

#### Scenario: 审计不进入 CDC

- **WHEN** 执行 DDL 后读取变更日志
- **THEN** 日志中不包含 `!audit/` 键

### Requirement: 审计查询

服务器 SHALL 提供按时间过滤、带数量上限的审计查询；结果 MUST 按时间升序。
查询接口 MUST 返回事件的完整字段，供 CLI 以 TSV 输出。

#### Scenario: 按时间过滤

- **WHEN** 查询 `--audit --audit-since <时间>`
- **THEN** 只返回该时间之后的事件，按时间升序
