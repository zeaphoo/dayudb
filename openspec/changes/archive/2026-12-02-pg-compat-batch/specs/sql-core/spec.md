# Spec Delta

## ADDED Requirements

### Requirement: 别名列清单与真值判断

`FROM t AS x(a, b)`、`FROM (query) AS x(a, b)`、`FROM f(...) AS x(a, b)` MUST 按位置
重命名结果列；数量不匹配 MUST 返回 `42601`。
`IS TRUE`/`IS FALSE`/`IS NOT TRUE`/`IS NOT FALSE`/`IS UNKNOWN` MUST 按三值逻辑求值
（`NULL IS TRUE` 为假，`NULL IS NOT TRUE` 为真）。

#### Scenario: 派生表列别名

- **WHEN** 执行 `SELECT id FROM (VALUES (1)) AS t(id)`
- **THEN** 输出列名为 `id`

#### Scenario: 数量不匹配

- **WHEN** 执行 `SELECT * FROM (SELECT 1) AS t(a, b)`
- **THEN** 返回 SQLSTATE `42601`

#### Scenario: IS TRUE

- **WHEN** 执行 `SELECT NULL IS TRUE` 与 `SELECT NULL IS NOT TRUE`
- **THEN** 分别返回假与真

### Requirement: 进制字面量与输入校验

整数字面量与字符串到整数的转换 MUST 接受 `0b`/`0o`/`0x` 前缀；
`pg_input_is_valid(text, type)` MUST 返回该文本能否转换为指定类型。
`VACUUM` MUST 被接受并作为空操作；`CREATE TABLE ... INHERITS` MUST 返回 `0A000`。

#### Scenario: 进制

- **WHEN** 执行 `SELECT int2 '0b100101'`、`SELECT 0o17`、`SELECT 0x1f`
- **THEN** 分别返回 37、15、31

#### Scenario: 输入校验

- **WHEN** 执行 `SELECT pg_input_is_valid('100000', 'int2')`
- **THEN** 返回假

#### Scenario: VACUUM

- **WHEN** 执行 `VACUUM (ANALYZE) t`
- **THEN** 返回成功（空操作）
