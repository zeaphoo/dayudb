# backup-and-monitoring Specification

## Purpose
定义逻辑备份与恢复的覆盖范围、一致性边界和失败语义，以及 pg_stat_activity、pg_stat_user_tables 等监控视图的对外行为。

## Requirements

### Requirement: 逻辑备份

`Database::dump()` SHALL 输出可被 `restore` 与 psql 执行的 SQL 脚本，内容 MUST 覆盖角色、序列、
表结构（含默认值、主键、唯一约束、`CHECK`）、全部行数据、索引、外键、RLS 开关与策略、对象属主、
表级授权与视图。导出 MUST 在单个读快照内完成，期间写入 MUST NOT 影响结果。

#### Scenario: 导出包含结构与数据

- **WHEN** 对一个含表、索引、外键、RLS 策略、授权与视图的库执行 `dump()`
- **THEN** 脚本中包含对应的 `CREATE TABLE`、`CREATE INDEX`、`ALTER TABLE ... FOREIGN KEY`、
  `CREATE POLICY`、`GRANT`、`CREATE VIEW` 与全部 `INSERT`

#### Scenario: 特殊值正确转义

- **WHEN** 表中含文本 `a'b`、`NULL` 与 `NUMERIC(10,2)` 的 `12.50`
- **THEN** 脚本中分别出现 `'a''b'`、`NULL` 与 `12.50`，恢复后值完全一致

### Requirement: 逻辑恢复

`restore()` SHALL 在单个事务内执行脚本，任一语句失败 MUST 整体回滚并报告失败的语句与 SQLSTATE。
脚本中的 `BEGIN` / `COMMIT` MUST 被忽略；序列的 `setval` MUST 在主事务提交后执行，
且恢复后的下一次 `nextval` MUST 与备份前一致。

#### Scenario: 恢复保持行为

- **WHEN** 把备份恢复到空库
- **THEN** 数据、约束、索引、外键级联、RLS 可见性、权限与序列行为与源库一致

#### Scenario: 失败整体回滚

- **WHEN** 脚本中间一条语句失败（例如引用不存在的表）
- **THEN** `restore()` 返回错误，且脚本已执行的部分全部回滚

### Requirement: 监控视图

服务器 SHALL 提供 `pg_stat_activity` 与 `pg_stat_user_tables` 兼容视图。
`pg_stat_activity` MUST 反映当前进程内会话的 `pid`、`usename`、`state`、`query` 与 `backend_start`；
会话结束后 MUST NOT 再出现。`pg_stat_user_tables.n_live_tup` MUST 反映当前行数。

#### Scenario: 观察会话

- **WHEN** 两个会话同时存在，其中一个是空闲状态
- **THEN** `pg_stat_activity` 中出现两行，`state` 分别为 `active` 与 `idle`

#### Scenario: 行数统计

- **WHEN** 表中插入 2 行后查询 `pg_stat_user_tables`
- **THEN** 该表的 `n_live_tup` 为 2
