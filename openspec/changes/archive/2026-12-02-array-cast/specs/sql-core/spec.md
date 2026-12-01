# Spec Delta

## ADDED Requirements

### Requirement: 数组 CAST

显式 CAST 到带 `[]` 后缀的类型 MUST 保留文本数组表示，不按元素类型解析；
`'{}'::int[]` MUST 得到空数组文本，`'{1,2}'::int[]` MUST 可用于 `VARIADIC`/`unnest`。
数组仍未列类型；数组运算符仍按未支持处理。

#### Scenario: 空数组 CAST

- **WHEN** 执行 `SELECT '{}'::int[]`
- **THEN** 返回 `{}`；`concat(VARIADIC '{}'::int[]) = ''` 为 true

#### Scenario: 非空数组 CAST

- **WHEN** 执行 `SELECT concat(VARIADIC '{1,2}'::int[])`
- **THEN** 返回 `12`
