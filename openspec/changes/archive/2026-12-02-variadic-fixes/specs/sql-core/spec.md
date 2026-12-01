# Spec Delta

## ADDED Requirements

### Requirement: VARIADIC 边界与 format 错误位置

`concat(VARIADIC NULL::type[])` MUST 返回 NULL；`concat_ws`/`format` 遇到 NULL 数组
MUST 按零个参数处理。`VARIADIC` 参数不是数组时 MUST 返回 `42804` 与
`VARIADIC argument must be an array`。`format` 的语义错误 MUST NOT 附带位置。

#### Scenario: NULL 数组

- **WHEN** 执行 `concat(VARIADIC NULL::int[]) IS NULL`
- **THEN** 返回 true；`concat_ws(',', VARIADIC NULL::int[])` 返回空串

#### Scenario: 非数组

- **WHEN** 执行 `concat_ws(',', VARIADIC 10)`
- **THEN** 返回 `42804`
