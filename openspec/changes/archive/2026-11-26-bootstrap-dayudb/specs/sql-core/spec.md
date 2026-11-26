# Spec Delta

## Purpose

定义 M0 阶段对外可见的 SQL 行为：支持哪些语句、类型与 NULL 如何工作、错误如何以 SQLSTATE 表达。
规格只描述行为，不限定解析器或执行器的实现方式。

## ADDED Requirements

### Requirement: 表定义与删除

`CREATE TABLE` SHALL 支持列名、类型、`PRIMARY KEY`、`NOT NULL`、`UNIQUE` 与表级主键；
`DROP TABLE` SHALL 删除表定义及其全部行；两者 SHALL 支持 `IF NOT EXISTS` / `IF EXISTS` 语义。

#### Scenario: 创建带主键的表

- **WHEN** 执行 `CREATE TABLE users (id BIGINT PRIMARY KEY, name TEXT NOT NULL)`
- **THEN** 建表成功，后续插入可按 `id` 唯一检索

#### Scenario: 重复建表

- **WHEN** 表 `users` 已存在，再次执行不带 `IF NOT EXISTS` 的同名 `CREATE TABLE`
- **THEN** 返回 SQLSTATE `42P07`，已有表与数据不受影响

#### Scenario: 删除表后数据不可见

- **WHEN** 对已有数据的表执行 `DROP TABLE`
- **THEN** 该表不再出现在 Catalog 中，后续查询返回 SQLSTATE `42P01`

### Requirement: 标识符大小写规则

未加引号的标识符 MUST 折叠为小写；双引号标识符 MUST 保留大小写并支持任意字符；同一标识符的两种写法 MUST 被视为不同名称。

#### Scenario: 未加引号折叠

- **WHEN** 执行 `CREATE TABLE Users (...)` 后查询 `SELECT * FROM users`
- **THEN** 查询成功，因为两者都折叠为 `users`

#### Scenario: 引号保留大小写

- **WHEN** 创建表 `"Users"` 后查询 `users`
- **THEN** 返回 SQLSTATE `42P01`，说明 `users` 与 `"Users"` 是不同对象

### Requirement: 插入与约束

`INSERT` SHALL 支持列清单、多行 `VALUES`、`DEFAULT` 与 `NULL`；违反 `NOT NULL`、`UNIQUE`、`PRIMARY KEY` 时 MUST 整条语句失败且不留下部分行。

#### Scenario: 主键冲突

- **WHEN** 表中已存在 `id = 1`，再插入 `id = 1`
- **THEN** 返回 SQLSTATE `23505`，表中仍只有一行 `id = 1`

#### Scenario: 非空约束

- **WHEN** 向 `NOT NULL` 列插入 NULL 或省略该列
- **THEN** 返回 SQLSTATE `23502`，整条语句不插入任何行

#### Scenario: 多行插入原子性

- **WHEN** 一条 `INSERT ... VALUES (1), (2)` 中第二行违反约束
- **THEN** 第一行也不被写入

### Requirement: 查询、过滤与排序

`SELECT` SHALL 支持 `*`、列清单与列别名，`WHERE` 中的比较、`AND`/`OR`/`NOT`、`IS NULL`/`IS NOT NULL`，
`ORDER BY` 多列升降序，以及 `LIMIT`/`OFFSET`；M0 MUST NOT 支持 join、聚合、子查询与窗口函数。

#### Scenario: 过滤与排序

- **WHEN** 执行 `SELECT id, name FROM users WHERE id > 1 ORDER BY id DESC LIMIT 2`
- **THEN** 只返回满足条件的行，按 `id` 降序，最多两行

#### Scenario: NULL 比较

- **WHEN** 查询 `WHERE name = NULL`
- **THEN** 不返回任何行（三值逻辑），必须使用 `IS NULL` 才能匹配

#### Scenario: 不支持的语法

- **WHEN** 执行包含 `JOIN`、`GROUP BY` 或子查询的语句
- **THEN** 返回 SQLSTATE `0A000`，错误信息说明该能力尚未支持

### Requirement: 更新与删除

`UPDATE` 与 `DELETE` SHALL 支持 `WHERE` 条件并返回受影响行数；无 `WHERE` 时 SHALL 作用于全表；更新主键 MUST 维护唯一性约束。

#### Scenario: 条件更新

- **WHEN** 执行 `UPDATE users SET name = 'x' WHERE id = 1`
- **THEN** 只有 `id = 1` 的行被修改，返回受影响行数 1

#### Scenario: 全表删除

- **WHEN** 执行不带 `WHERE` 的 `DELETE FROM users`
- **THEN** 表中所有行被删除，返回受影响行数等于删除前行数

### Requirement: 显式事务

`BEGIN`、`COMMIT`、`ROLLBACK` SHALL 控制一个会话内的事务边界；未显式开启事务时，每条语句 MUST 自动提交；事务内语句失败后，事务 MUST 保持可继续执行或可回滚，不得静默提交部分结果。

#### Scenario: 回滚整组语句

- **WHEN** 执行 `BEGIN`、两条 `INSERT`、然后 `ROLLBACK`
- **THEN** 两条插入都不可见

#### Scenario: 自动提交

- **WHEN** 未执行 `BEGIN` 而直接执行一条成功的 `INSERT`
- **THEN** 语句返回后新会话立即可见该行

### Requirement: 类型与 NULL 语义

M0 SHALL 支持 `BIGINT`、`DOUBLE PRECISION`、`TEXT`、`BOOLEAN` 与 NULL；
类型不匹配时 MUST 返回 `42804` 或按明确文档化的隐式转换规则处理，不得静默截断；
布尔运算与比较 MUST 遵循 SQL 三值逻辑。

#### Scenario: 类型不匹配

- **WHEN** 向 `BIGINT` 列插入 `'abc'`
- **THEN** 返回 SQLSTATE `42804`，且不写入该行

#### Scenario: 三值逻辑

- **WHEN** 计算 `NULL AND FALSE` 与 `NULL OR TRUE`
- **THEN** 结果分别为 `FALSE` 与 `TRUE`

### Requirement: 错误码与错误信息

所有 SQL 错误 MUST 携带五字符 SQLSTATE，M0 至少覆盖 `42601`（语法）、`42P01`（表不存在）、
`42703`（列不存在）、`42P07`（表已存在）、`23505`（唯一冲突）、`23502`（非空）、
`42804`（类型不匹配）、`0A000`（不支持）、`40001`（事务冲突/重试）。

#### Scenario: 引用不存在的表

- **WHEN** 查询 `SELECT * FROM missing`
- **THEN** 返回 SQLSTATE `42P01`，错误信息包含对象名 `missing`

#### Scenario: 引用不存在的列

- **WHEN** 查询 `SELECT nope FROM users`
- **THEN** 返回 SQLSTATE `42703`，错误信息包含列名 `nope`

#### Scenario: 语法错误定位

- **WHEN** 执行 `SELECT FROM`
- **THEN** 返回 SQLSTATE `42601`，错误信息包含出错位置（行、列或字符偏移）
