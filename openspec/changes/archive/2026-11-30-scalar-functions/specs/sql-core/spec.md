# Spec Delta

## ADDED Requirements

### Requirement: 常用标量函数

服务器 SHALL 提供条件函数 `coalesce`/`greatest`/`least`、字符串函数（`length`、`octet_length`、
`upper`、`lower`、`substr`、`replace`、`trim` 系列、`concat`、`left`、`right`、`strpos`、
`repeat`、`reverse`、`lpad`、`rpad`）、数学函数（`abs`、`mod`、`sqrt`、`power`、`round`、
`floor`、`ceil`、`trunc`）、时间函数（`now`、`current_timestamp`、`current_date`、
`current_time`、`localtimestamp`）以及 `extract(field from value)`。
字符串函数在 `NULL` 输入时 MUST 返回 `NULL`（`concat` MUST 跳过 `NULL`）；
非文本参数 MUST 返回 `42804`；`sqrt` 负数 MUST 返回 `2201F`；除零 MUST 返回 `22012`。

#### Scenario: COALESCE 与 NULL

- **WHEN** 执行 `SELECT coalesce(NULL, NULL, 7)`
- **THEN** 返回 `7`

#### Scenario: 字符串与长度

- **WHEN** 执行 `SELECT length('héllo'), octet_length('héllo')`
- **THEN** 返回 `5` 与 `6`

#### Scenario: 数值舍入

- **WHEN** 执行 `SELECT round(2.5), round(-2.5), round(12.345, 2)`
- **THEN** 返回 `3`、`-3`、`12.35`

#### Scenario: extract

- **WHEN** 执行 `SELECT extract(year from CAST('2021-03-04 05:06:07' AS TIMESTAMP))`
- **THEN** 返回 `2021`

#### Scenario: 错误码

- **WHEN** 执行 `SELECT length(1)` 或 `SELECT sqrt(-1)`
- **THEN** 分别返回 `42804` 与 `2201F`
