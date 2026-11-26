# Proposal: m2-relational-queries

## Why

M1 只能做单表过滤、排序与索引查找，没有 join、聚合、子查询、集合运算、视图与序列，
无法支撑真实的关系型工作负载（TPC-H 类查询一条都跑不了）。M2 把这些关系能力补齐，
让 dayudb 从「单表 KV+SQL」变成可用的关系型数据库。

## What Changes

- **连接**：`INNER` / `LEFT` / `RIGHT` / `FULL` / `CROSS JOIN`，`ON` / `USING`，
  多表 `FROM`（逗号连接）、表别名、限定列名；执行器支持嵌套循环连接与哈希连接。
- **聚合**：`COUNT(*)` / `COUNT(expr)` / `SUM` / `AVG` / `MIN` / `MAX`，
  `GROUP BY`（多列）、`HAVING`、`SELECT DISTINCT`；NULL 与空输入语义按 SQL 标准。
- **子查询**：标量子查询、`IN` / `NOT IN`、`EXISTS` / `NOT EXISTS`、相关子查询、
  `FROM (SELECT ...) alias` 派生表；标量子查询多行返回 `21000`。
- **集合运算**：`UNION [ALL]`、`INTERSECT [ALL]`、`EXCEPT [ALL]`，列数与类型对齐，
  结果可继续 `ORDER BY` / `LIMIT` / `OFFSET`。
- **视图**：`CREATE [OR REPLACE] VIEW`、`DROP VIEW`、列别名；查询时展开为派生表。
- **序列**：`CREATE/DROP SEQUENCE`、`nextval` / `currval` / `setval`，
  支持 `START` / `INCREMENT` / `MINVALUE` / `MAXVALUE` / `CYCLE`；
  列 `DEFAULT nextval('seq')` 与 `INSERT` 省略列。
- **计划与诊断**：`EXPLAIN` 新增 `HashJoin` / `NestedLoopJoin` / `HashAggregate` / `Distinct` /
  `SetOp` / `Subquery` / `Values` 节点；规则化选择哈希连接或嵌套循环。
- **Catalog v3**：列默认值、视图定义、序列定义；兼容 M0/M1 的 v1/v2 元数据。

**明确不做**：窗口函数、CTE、`LATERAL`、外键、触发器、物化视图、`SERIALIZABLE`、
代价优化器、join 重排、聚合 spill、并行执行。

## Capabilities

### New Capabilities

- `relational-queries`：多表连接、聚合与分组、DISTINCT、子查询、集合运算的语义与计划行为。
- `views-and-sequences`：视图定义/展开/删除，序列生成与并发语义，列默认值。

### Modified Capabilities

- `secondary-indexes`：新增「连接内表等值查找可使用索引」的要求。
- `storage-engine`：新增序列 key 布局与 Catalog v3 的向后兼容要求。

## Impact

- 新增执行器算子与计划节点，`dayudb-sql/src/exec.rs` 拆分为 planner / operators / binder 模块。
- Catalog 增加列默认值、视图、序列元数据；表元数据版本升至 v3，v1/v2 继续可读。
- 序列 `nextval` 会获取锁并独立提交，**不受外层事务回滚影响**（PostgreSQL 语义）。
- 哈希连接/聚合在内存中构建哈希表，M2 不落盘；大结果集风险记录在文档，M5 再引入 spill。
- 新增 SQLSTATE：`21000`（标量子查询多行）、`42702`（列名歧义）、`42P17`（视图递归）、
  `42804`（集合运算类型不匹配）、`55000`（序列状态错误）。
- TPC-H 子集将成为 M2 验收基准（至少 10 条查询结果正确）。
