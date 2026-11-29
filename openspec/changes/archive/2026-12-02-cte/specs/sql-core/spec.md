# Spec Delta

## ADDED Requirements

### Requirement: 非递归 CTE

`WITH name [(columns)] AS (query) [, ...] SELECT ...` MUST 可用；CTE MUST 能引用
同一 `WITH` 列表中更早定义的 CTE。列清单 MUST 按位置重命名结果列，数量不匹配
MUST 返回 `42601`。
`WITH RECURSIVE` 与 `AS MATERIALIZED` MUST 返回 `0A000`；`AS NOT MATERIALIZED` MAY 接受。
CTE 自引用且未声明 `RECURSIVE` MUST 返回 `42P01`。
CTE 每次被引用 MUST 重新执行（与 PostgreSQL 12+ 的内联语义一致）。

#### Scenario: 基本 CTE

- **WHEN** 执行 `WITH c AS (SELECT 1 AS x) SELECT * FROM c`
- **THEN** 返回一行 `1`

#### Scenario: 列别名

- **WHEN** 执行 `WITH c(a) AS (SELECT 2) SELECT a FROM c`
- **THEN** 返回 `2`；`WITH c(a, b) AS (SELECT 1)` 返回 `42601`

#### Scenario: 链式引用

- **WHEN** 执行 `WITH a AS (SELECT 1 AS x), b AS (SELECT x + 1 AS y FROM a) SELECT y FROM b`
- **THEN** 返回 `2`

#### Scenario: 多次引用

- **WHEN** 执行 `WITH c AS (SELECT 1 AS x) SELECT a.x, b.x FROM c a, c b`
- **THEN** 返回一行两列，均为 `1`

#### Scenario: 递归与物化

- **WHEN** 执行 `WITH RECURSIVE ...` 或 `WITH c AS MATERIALIZED (...)`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: 自引用

- **WHEN** 执行 `WITH c AS (SELECT * FROM c) SELECT * FROM c`
- **THEN** 返回 SQLSTATE `42P01`
