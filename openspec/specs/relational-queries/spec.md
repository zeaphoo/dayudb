# relational-queries Specification

## Purpose
定义 M2 的关系查询行为：多表连接、聚合与分组、去重、子查询与集合运算的语义，
以及这些操作在 `EXPLAIN` 中的计划节点。

## Requirements

### Requirement: 多表 FROM、别名与限定名

`FROM` SHALL 支持多个表（逗号连接）、表别名与 `schema.table` 形式的限定列名；
同表自连接 MUST 使用别名；未限定列名在多个表中存在时 MUST 返回 `42702`；
限定名引用不存在的表/列 MUST 返回 `42P01`/`42703`。

#### Scenario: 自连接

- **WHEN** 执行 `SELECT a.id FROM t a, t b WHERE a.id = b.id`
- **THEN** 查询成功，`a.id` 与 `b.id` 可分别引用

#### Scenario: 歧义列

- **WHEN** 两张表都有 `id`，查询 `SELECT id FROM a, b`
- **THEN** 返回 SQLSTATE `42702`

#### Scenario: 未知限定名

- **WHEN** 查询 `SELECT x.id FROM a`
- **THEN** 返回 SQLSTATE `42P01`

### Requirement: JOIN 类型与 NULL 扩展

`JOIN` SHALL 支持 `INNER`、`LEFT`、`RIGHT`、`FULL`、`CROSS` 与 `ON` / `USING`；
外连接中未匹配的一侧 MUST 以 NULL 补齐；`USING` 列 MUST 只输出一次且可用于后续引用；
`CROSS JOIN` MUST NOT 接受 `ON` 子句。

#### Scenario: LEFT JOIN 补 NULL

- **WHEN** 左表有 2 行、右表只匹配 1 行，执行 `LEFT JOIN`
- **THEN** 结果 2 行，未匹配行的右表列为 NULL

#### Scenario: USING 输出列

- **WHEN** 两表都有 `id` 并执行 `JOIN ... USING (id)`
- **THEN** 结果只有一列 `id`，无歧义

#### Scenario: CROSS JOIN

- **WHEN** 左右表各有 3 行，执行 `CROSS JOIN`
- **THEN** 返回 9 行，无连接条件

### Requirement: 聚合与分组

`COUNT(*)`、`COUNT(expr)`、`SUM`、`AVG`、`MIN`、`MAX` SHALL 与 `GROUP BY` / `HAVING` 配合；
`GROUP BY` 中 NULL MUST 归为同一组；无 `GROUP BY` 时 MUST 返回恰好一行（空输入除外）；
`SUM` / `AVG` MUST 忽略 NULL，空输入时返回 NULL，`COUNT` 返回 0。

#### Scenario: 分组计数

- **WHEN** 对 `age` 分组执行 `SELECT age, COUNT(*) FROM t GROUP BY age`
- **THEN** 每个不同 `age`（含 NULL 组）返回一行计数

#### Scenario: HAVING 过滤

- **WHEN** 执行 `GROUP BY age HAVING COUNT(*) > 1`
- **THEN** 只返回计数大于 1 的分组

#### Scenario: 空输入聚合

- **WHEN** 对空表执行 `SELECT COUNT(*), SUM(x) FROM t`
- **THEN** 返回一行，`COUNT = 0` 且 `SUM = NULL`

#### Scenario: 聚合类型

- **WHEN** 对 `BIGINT` 列执行 `SUM`
- **THEN** 返回 `NUMERIC`，不因溢出截断

### Requirement: DISTINCT

`SELECT DISTINCT` SHALL 在投影后去重；NULL MUST 视为彼此相等；
`DISTINCT` 与 `ORDER BY` 同时使用时 MUST 先去重再排序。

#### Scenario: 去重

- **WHEN** 执行 `SELECT DISTINCT age FROM t`
- **THEN** 相同 `age`（含多个 NULL）只出现一次

#### Scenario: 多列去重

- **WHEN** 执行 `SELECT DISTINCT a, b FROM t`
- **THEN** 按 `(a, b)` 整组去重

### Requirement: 子查询

SHALL 支持标量子查询、`IN` / `NOT IN`、`EXISTS` / `NOT EXISTS`、相关子查询与派生表；
标量子查询返回多于一行 MUST 返回 `21000`，零行 MUST 返回 NULL；
派生表 MUST 有别名；子查询中的列解析 MUST 优先内层作用域，再逐层向外。

#### Scenario: 标量子查询

- **WHEN** 执行 `SELECT (SELECT max(x) FROM b) FROM a`
- **THEN** 返回单值；若子查询返回 2 行则报 `21000`

#### Scenario: 相关 EXISTS

- **WHEN** 执行 `SELECT * FROM a WHERE EXISTS (SELECT 1 FROM b WHERE b.id = a.id)`
- **THEN** 仅返回在 `b` 中有匹配的 `a` 行

#### Scenario: 派生表

- **WHEN** 执行 `SELECT * FROM (SELECT id FROM t) s WHERE s.id > 0`
- **THEN** 查询成功并可按 `s.id` 引用

#### Scenario: NOT IN 与 NULL

- **WHEN** 子查询结果包含 NULL 且外层值不匹配
- **THEN** `NOT IN` 返回 UNKNOWN，不返回该行

### Requirement: 集合运算

`UNION [ALL]`、`INTERSECT [ALL]`、`EXCEPT [ALL]` SHALL 按位置对齐列；
列数不一致 MUST 返回 `42601`，类型无法统一 MUST 返回 `42804`；
`ALL` MUST 保留重复，非 `ALL` MUST 去重；`ORDER BY` / `LIMIT` MUST 作用于最终结果。

#### Scenario: UNION 去重

- **WHEN** 两个分支都包含值 1，执行 `UNION`
- **THEN** 结果中 1 只出现一次

#### Scenario: UNION ALL

- **WHEN** 两个分支都包含值 1，执行 `UNION ALL`
- **THEN** 结果中 1 出现两次

#### Scenario: 类型不匹配

- **WHEN** `SELECT 1 UNION SELECT DATE '2026-01-01'`
- **THEN** 返回 SQLSTATE `42804`

#### Scenario: EXCEPT ALL

- **WHEN** 左分支有 3 个 1，右分支有 1 个 1，执行 `EXCEPT ALL`
- **THEN** 结果保留 2 个 1

### Requirement: 计划与 EXPLAIN

`EXPLAIN` SHALL 为连接、聚合、去重、子查询与集合运算输出对应节点：
`HashJoin` / `NestedLoopJoin`、`HashAggregate`、`Distinct`、`Subquery`、`SetOp`；
等值连接 MUST 优先选择 `HashJoin`，非等值连接 MUST 使用 `NestedLoopJoin`；
M2 MUST NOT 声称做过代价估算或连接重排。

#### Scenario: 等值连接计划

- **WHEN** 执行 `EXPLAIN SELECT * FROM a JOIN b ON a.id = b.id`
- **THEN** 输出包含 `HashJoin`

#### Scenario: 非等值连接计划

- **WHEN** 执行 `EXPLAIN SELECT * FROM a JOIN b ON a.id > b.id`
- **THEN** 输出包含 `NestedLoopJoin`

#### Scenario: 聚合计划

- **WHEN** 执行 `EXPLAIN SELECT count(*) FROM t GROUP BY x`
- **THEN** 输出包含 `HashAggregate`

### Requirement: 单表查询的流式扫描

单表 `SELECT` 在不含聚合、`GROUP BY`、`HAVING`、`DISTINCT`、`ORDER BY` 与行锁时，
服务器 MUST 逐行读取存储并在读取过程中完成过滤与投影；存在 `LIMIT` 时 MUST 在取够行数后
停止读取剩余行，`OFFSET` MUST 通过逐行跳过实现。相关子查询（存在外层列上下文）MUST NOT
使用该路径。

#### Scenario: LIMIT 提前终止

- **WHEN** 表中有 1000 行，执行 `SELECT id FROM big LIMIT 1`
- **THEN** 只从存储读取 1 行

#### Scenario: OFFSET 逐行跳过

- **WHEN** 执行 `SELECT id FROM big LIMIT 2 OFFSET 5`
- **THEN** 从存储读取 7 行，返回第 6、7 行

#### Scenario: 过滤后提前终止

- **WHEN** 执行 `SELECT id FROM big WHERE id = 500 LIMIT 1`
- **THEN** 读到第 501 行即停止

#### Scenario: 需要排序时回退

- **WHEN** 执行 `SELECT id FROM big ORDER BY id DESC LIMIT 1`
- **THEN** 允许读取整表（物化排序），结果正确
