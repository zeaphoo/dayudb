# Proposal: 求值错误位置与 PG 类型名

## Why

`text`/`boolean` 上游差异只剩错误位置：`length(42)` 与 `3 || 4.0` 缺少 `LINE/caret`，
且消息使用内部类型名（BIGINT/DOUBLE）。

## What Changes

- 表达式增加 `Expr::At(inner, byte_offset)`；函数调用与 `||` 携带源码位置；
- 求值错误通过 `Error::with_position` 附加位置，服务端转为 1-based 字符位置；
- `length`/`||` 使用 PG 风格类型名（`integer`/`numeric`）与 HINT；
- 修复 `right(text, 负数)` 的语义。

## Impact

- 受影响 capability：`sql-core`。
- 仅函数调用与 `||` 带位置；其他表达式仍无 `LINE/caret`。
