# Spec Delta

## ADDED Requirements

### Requirement: 文本函数与拼接优先级

`||` MUST 低于 `+`/`-`、高于比较运算。
`concat_ws(sep, ...)` MUST 忽略 NULL 参数并用分隔符连接；`sep` 为 NULL 时返回 NULL。
`quote_literal(text)` MUST 用单引号包裹并转义；包含反斜杠时使用 `E'...'`。
`to_date(text, 'YYYYMMDD'|'YYYY-MM-DD')` MUST 返回 DATE。
`format()` MUST 支持 `%s`、`%I`、`%L`、`%%` 与 `%n$...`；参数不足/非法格式 `22023`。

#### Scenario: 拼接优先级

- **WHEN** 执行 `SELECT 'four: ' || 2 + 2`
- **THEN** 返回 `four: 4`

#### Scenario: concat_ws

- **WHEN** 执行 `SELECT concat_ws('#', 1, 2, NULL, 3)`
- **THEN** 返回 `1#2#3`；分隔符为 NULL 时返回 NULL

#### Scenario: format

- **WHEN** 执行 `SELECT format('INSERT INTO %I VALUES(%L,%L)', 'mytab', 10, 'Hello')`
- **THEN** 返回 `INSERT INTO mytab VALUES('10','Hello')`
