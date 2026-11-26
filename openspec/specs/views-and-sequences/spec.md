# views-and-sequences Specification

## Purpose
定义视图、序列与列默认值的对外行为：如何创建与删除、查询时如何展开、序列在并发与事务中的语义，
以及 `INSERT` 省略列时默认值如何生效。

## Requirements

### Requirement: 视图 DDL 与展开

`CREATE [OR REPLACE] VIEW name [(column, ...)] AS <select>` SHALL 创建视图；
`DROP VIEW [IF EXISTS] name` SHALL 删除视图；视图名与表名共享命名空间，
冲突 MUST 返回 `42P07`；查询视图 MUST 等价于执行其定义并套用列别名；
视图定义引用自身（直接或间接）MUST 返回 `42P17`。

#### Scenario: 查询视图

- **WHEN** 创建 `v AS SELECT id, name FROM users` 后执行 `SELECT * FROM v`
- **THEN** 返回与直接查询 `users` 相同的列与行

#### Scenario: 列别名

- **WHEN** 创建 `v (a, b) AS SELECT id, name FROM users`
- **THEN** 查询 `v` 的列名为 `a`、`b`

#### Scenario: 重复名称

- **WHEN** 已存在表 `v` 时执行 `CREATE VIEW v AS SELECT 1`
- **THEN** 返回 SQLSTATE `42P07`

#### Scenario: 递归视图

- **WHEN** 视图定义直接引用自身
- **THEN** 返回 SQLSTATE `42P17`

### Requirement: 视图依赖

删除被视图引用的表 SHALL 被允许；之后查询该视图 MUST 返回 `42P01`，不得返回陈旧数据；
M2 MUST NOT 提供 `CASCADE` 自动删除依赖视图。

#### Scenario: 删除基表后查询视图

- **WHEN** 删除视图引用的表后查询视图
- **THEN** 返回 SQLSTATE `42P01`，错误信息包含缺失表名

#### Scenario: DROP VIEW 后不可查询

- **WHEN** 执行 `DROP VIEW v` 后查询 `v`
- **THEN** 返回 SQLSTATE `42P01`

### Requirement: 序列 DDL 与参数

`CREATE SEQUENCE` SHALL 支持 `START WITH`、`INCREMENT BY`、`MINVALUE`、`MAXVALUE`、`CYCLE` / `NO CYCLE`；
默认 `START = 1`、`INCREMENT = 1`、`MINVALUE = 1`、`MAXVALUE = i64::MAX`；
非法参数（如 `MINVALUE > MAXVALUE`、`INCREMENT = 0`）MUST 返回 `22023`；
`DROP SEQUENCE [IF EXISTS]` SHALL 删除定义，不存在的序列按 `IF EXISTS` 语义处理。

#### Scenario: 默认参数

- **WHEN** 创建序列并连续调用 `nextval`
- **THEN** 返回 `1`、`2`、`3`

#### Scenario: 负增量

- **WHEN** 创建 `INCREMENT BY -1 START WITH 10` 的序列
- **THEN** `nextval` 返回 `10`、`9`、`8`

#### Scenario: 非法参数

- **WHEN** 执行 `CREATE SEQUENCE s INCREMENT BY 0`
- **THEN** 返回 SQLSTATE `22023`

### Requirement: 序列取值语义

`nextval(name)` SHALL 原子地推进序列并返回新值，并发调用 MUST NOT 返回重复值；
`currval(name)` SHALL 返回当前会话最近一次 `nextval` 的值，未调用过 MUST 返回 `55000`；
`setval(name, value)` SHALL 设置当前值并返回该值；
到达边界时无 `CYCLE` MUST 返回 `55000`，有 `CYCLE` MUST 回绕。

#### Scenario: 并发唯一

- **WHEN** 4 个会话并发各调用 `nextval` 100 次
- **THEN** 400 个返回值互不重复

#### Scenario: currval 会话隔离

- **WHEN** 会话 A 调用 `nextval` 后，会话 B 调用 `currval`
- **THEN** B 返回 `55000`，A 返回自己的值

#### Scenario: 边界与循环

- **WHEN** 无 `CYCLE` 的序列到达 `MAXVALUE` 后再次 `nextval`
- **THEN** 返回 `55000`；配置 `CYCLE` 时回到 `MINVALUE`

### Requirement: 序列不受事务回滚影响

`nextval` 的结果 MUST 独立于外层事务：事务回滚 MUST NOT 让序列值回退，也 MUST NOT 复用已返回的值；
序列状态 MUST 持久化并在重启后继续。

#### Scenario: 回滚不回收

- **WHEN** 事务内调用 `nextval` 后回滚，再次调用 `nextval`
- **THEN** 返回递增后的新值，不重复旧值

#### Scenario: 重启后继续

- **WHEN** 调用 `nextval` 后关闭并重新打开数据库
- **THEN** 下一次 `nextval` 返回更大的值

### Requirement: 列默认值与 nextval

`CREATE TABLE` SHALL 支持 `DEFAULT <expr>`；`INSERT` 省略列时 MUST 求值默认表达式；
显式插入 NULL MUST 保留 NULL，不替换为默认值；默认表达式 MUST 持久化，
支持 `nextval('seq')` 且每行独立求值。

#### Scenario: 省略列使用默认值

- **WHEN** 列定义为 `DEFAULT 42`，执行不包含该列的 `INSERT`
- **THEN** 新行该列为 `42`

#### Scenario: 显式 NULL

- **WHEN** 列有默认值但 `INSERT` 显式写入 NULL
- **THEN** 该列为 NULL

#### Scenario: 默认序列

- **WHEN** 列定义为 `DEFAULT nextval('s')` 并连续插入两行
- **THEN** 两行获得不同的递增值

#### Scenario: 重启后默认值仍生效

- **WHEN** 重启后再次插入省略列的行
- **THEN** 仍使用已持久化的默认表达式
