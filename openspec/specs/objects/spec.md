# objects Specification

## Purpose
定义生成列的写入求值与显式写入限制、物化视图的创建与刷新，以及两者在目录视图和备份恢复中的对外行为。

## Requirements

### Requirement: 生成列

服务器 SHALL 支持 `col type GENERATED ALWAYS AS (expr) STORED`。生成列 MUST 在 `INSERT` 与 `UPDATE`
之后按表达式重新计算；显式写入生成列 MUST 返回 SQLSTATE `428C9`；生成列与 `DEFAULT` 互斥，
同时声明 MUST 返回 `42601`。表达式引用 NULL 时结果 MUST 为 NULL（除非表达式另有定义）。

#### Scenario: 插入后自动计算

- **WHEN** `total BIGINT GENERATED ALWAYS AS (price * qty) STORED`，插入 `price = 10, qty = 3`
- **THEN** `total` 为 30

#### Scenario: 更新后重算

- **WHEN** 把 `qty` 改为 5
- **THEN** `total` 变为 50

#### Scenario: 显式写入被拒绝

- **WHEN** `INSERT INTO t (id, price, total) VALUES (1, 10, 99)`
- **THEN** 返回 SQLSTATE `428C9`

### Requirement: 物化视图

服务器 SHALL 支持 `CREATE MATERIALIZED VIEW [IF NOT EXISTS] name [(columns)] AS SELECT ...`、
`REFRESH MATERIALIZED VIEW name` 与 `DROP MATERIALIZED VIEW [IF EXISTS] name`。
创建时 MUST 物化查询结果；基表后续变化 MUST NOT 自动反映，直到 `REFRESH`。
`REFRESH` MUST 在同一事务内整体替换数据。重名对象 MUST 返回 `42P07`，操作不存在的物化视图 MUST 返回 `42P01`。

#### Scenario: 快照语义

- **WHEN** 物化视图定义完成后向基表插入新行
- **THEN** 物化视图仍返回旧结果，直到执行 `REFRESH MATERIALIZED VIEW`

#### Scenario: 刷新后可见

- **WHEN** 执行 `REFRESH MATERIALIZED VIEW big`
- **THEN** 物化视图包含基表的最新结果

### Requirement: 物化视图元数据

`pg_class` MUST 为物化视图输出 `relkind = 'm'`；服务器 MUST 提供 `pg_matviews` 视图，
包含 `schemaname`、`matviewname`、`matviewowner`、`ispopulated`、`definition`。

#### Scenario: 查询物化视图列表

- **WHEN** 创建物化视图后查询 `pg_matviews`
- **THEN** 返回该物化视图的名称、`ispopulated = true` 与定义 SQL
