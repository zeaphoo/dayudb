# Spec Delta

## ADDED Requirements

### Requirement: 大小函数与 PG 单位边界

`pg_size_pretty` MUST 使用 PG 的 `10×1024` 单位边界与半数舍入；`numeric` 输入 MUST
保留整数精度（不能因 f64 丢位）。`pg_size_bytes` MUST 支持 bytes/B/kB/MB/GB/TB/PB，
大小写不敏感；非法单位 MUST 在 DETAIL 中保留原文并给出 HINT；超出 bigint 表示范围
MUST 返回 `22003`。

#### Scenario: 单位边界

- **WHEN** 执行 `pg_size_pretty(10485247::bigint)` 与 `pg_size_pretty(10485248::bigint)`
- **THEN** 返回 `10239 kB` 与 `10 MB`

#### Scenario: numeric 大值

- **WHEN** 执行 `pg_size_pretty(11528652096115048447)`
- **THEN** 返回 `10239 PB`，不因浮点转换丢失末位

#### Scenario: 非法单位

- **WHEN** 执行 `pg_size_bytes('1 AB')`
- **THEN** 返回 `22023`，DETAIL 为 `Invalid size unit: "AB".`，HINT 列出合法单位
