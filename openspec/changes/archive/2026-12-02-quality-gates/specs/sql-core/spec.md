# Spec Delta

## ADDED Requirements

### Requirement: 冻结构造与数组后缀必须报错

冻结清单中的构造 MUST 返回明确错误：窗口函数与递归 CTE 为 `0A000`，
`SERIALIZABLE` 为 `0A000`，依赖 `pg_dump` 的系统函数为 `42883`。
`INT[]` 等数组列类型 MUST 返回 `0A000`，MUST NOT 被静默忽略后缀后按标量继续执行。
表达式级下标/字段访问 MAY 保留解析（psql `\d` 的 `int2vector` 查询依赖）。

#### Scenario: 数组列

- **WHEN** 执行 `CREATE TABLE t (id BIGINT PRIMARY KEY, v INT[])`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: 冻结项

- **WHEN** 执行窗口函数、递归 CTE 或 `BEGIN ISOLATION LEVEL SERIALIZABLE`
- **THEN** 分别返回 SQLSTATE `0A000`
