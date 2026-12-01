# Spec Delta

## ADDED Requirements

### Requirement: FROM 表函数与嵌套 SRF

`FROM generate_series(start, stop[, step])` MUST 按值返回单列行，列名 MUST 为别名或函数名。
`FROM unnest(array)` MUST 逐元素返回行。未知表函数 MUST 返回 `42883`。
投影中的 SRF 参数 MUST 递归展开；多个 SRF 参数按位置 zip，标量参数广播。
`FROM` 中嵌套 SRF MUST 返回 `0A000`。

#### Scenario: FROM generate_series

- **WHEN** 执行 `SELECT * FROM generate_series(1, 3)`
- **THEN** 返回 3 行，值为 `1`、`2`、`3`

#### Scenario: 嵌套 SRF 参数

- **WHEN** 执行 `SELECT generate_series(1, generate_series(1, 3))`
- **THEN** 返回 6 行：`1,1,2,1,2,3`

#### Scenario: FROM 内嵌套 SRF

- **WHEN** 执行 `SELECT * FROM generate_series(1, generate_series(1, 3))`
- **THEN** 返回 `0A000` 与 `set-returning functions must appear at top level of FROM`
