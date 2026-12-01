# Spec Delta

## ADDED Requirements

### Requirement: VARIADIC 数组参数

函数调用中的 `VARIADIC array_expr` MUST 在求值前展开为普通参数；
数组成员 MUST 按原顺序传入；NULL 数组 MUST 展开为零个参数。
`FROM` 表函数的 `VARIADIC` 参数 MUST 返回 `0A000`。

#### Scenario: format 与 concat

- **WHEN** 执行 `SELECT format('%s, %s', VARIADIC array['Hello', 'World'])`
- **THEN** 返回 `Hello, World`
- **WHEN** 执行 `SELECT concat(VARIADIC array[1, 2, 3])`
- **THEN** 返回 `123`

#### Scenario: NULL 数组

- **WHEN** 执行 `SELECT concat_ws(',', VARIADIC NULL::int[])`
- **THEN** 返回空字符串（零个参数）
