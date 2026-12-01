# Proposal: VARIADIC 边界与 format 错误位置

## Why

`text` 剩余差异中，`concat(VARIADIC NULL)` 应为 NULL、非数组 VARIADIC 应报错，
`format` 的语义错误在 PG 中没有 `LINE/caret`。

## What Changes

- `concat(VARIADIC NULL::int[])` 返回 NULL；`concat_ws`/`format` 仍按零参数处理；
- 非数组 `VARIADIC` 返回 `42804 VARIADIC argument must be an array`；
- `format` 的语义错误不附加源码位置。

## Impact

- 受影响 capability：`sql-core`。
- `text` 只剩 DateStyle 与 bool→text[] 转换差异。
