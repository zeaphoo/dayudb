# Proposal: 带类型字面量的错误位置与 CAST 列名

## Why

`boolean` 上游差异只剩 `bool 'test'` 这类字面量的 `LINE/caret`，以及
`0::boolean` 的输出列名应为声明类型 `bool`。

## What Changes

- `try_typed_literal` 返回的表达式包到 `Expr::At`，位置指向字符串字面量；
- 未起别名时，`Expr::Cast` 的输出列名取声明类型名（`bool`/`int4`/`text`…）。

## Impact

- 受影响 capability：`sql-core`。
- `boolean` 上游文件整文件通过。
