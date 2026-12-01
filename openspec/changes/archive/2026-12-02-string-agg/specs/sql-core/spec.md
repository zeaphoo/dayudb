# Spec Delta

## ADDED Requirements

### Requirement: string_agg 聚合

`string_agg(value, delimiter)` MUST 按分组拼接非 NULL 值；行间使用该行的 delimiter；
全为 NULL 时 MUST 返回 NULL。聚合内 `ORDER BY` MUST 生效。

#### Scenario: 分组拼接

- **WHEN** 执行 `SELECT g, string_agg(v, ',') FROM t GROUP BY g`
- **THEN** 每组内非空值按行顺序用 `,` 拼接

#### Scenario: 忽略 NULL

- **WHEN** 组内值为 `x`、NULL、`y`
- **THEN** 结果为 `x,y`，不会出现连续分隔符
