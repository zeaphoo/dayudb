# Spec Delta

## ADDED Requirements

### Requirement: generate_series、空值计数与大小函数

`generate_series(start, stop[, step])` MUST 作为表达式 SRF 按行返回整数；
`step = 0` MUST 返回 `22023`；结果超过 100 万行 MUST 返回 `54000`。
`num_nulls(...)`/`num_nonnulls(...)` MUST 统计参数中的 NULL/非 NULL 个数。
`pg_size_bytes(text)` MUST 解析 bytes/B/kB/MB/GB/TB/PB（大小写不敏感）；
`pg_size_pretty(bigint|numeric)` MUST 按 PG 单位输出。
超出 `i64` 的整数字面量 MUST 按 `NUMERIC` 解析。

#### Scenario: generate_series

- **WHEN** 执行 `SELECT generate_series(1, 3)` 与 `SELECT generate_series(1, 5, 2)`
- **THEN** 分别返回 `1,2,3` 与 `1,3,5`

#### Scenario: 空值计数

- **WHEN** 执行 `SELECT num_nulls(1, NULL, NULL)` 与 `num_nonnulls(1, NULL, 2)`
- **THEN** 返回 `2` 与 `2`

#### Scenario: 大小函数

- **WHEN** 执行 `SELECT pg_size_bytes('1kB')` 与 `SELECT pg_size_pretty(1000000::bigint)`
- **THEN** 返回 `1024` 与 `977 kB`

#### Scenario: 超大整数与最小 bigint

- **WHEN** 执行 `SELECT 11528652096115048447` 与 `SELECT '-9223372036854775808'::bigint`
- **THEN** 前者按 `NUMERIC` 返回，后者返回最小 bigint
