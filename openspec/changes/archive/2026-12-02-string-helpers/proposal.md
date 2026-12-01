# Proposal: 文本函数与 `||` 优先级

## Why

上游 `text` 回归大量使用 `concat_ws`、`quote_literal`、`format`、`to_date`；
`'four: ' || 2 + 2` 也暴露出 `||` 与 `+` 的优先级错误（当前解析成 `('four: ' || 2) + 2`）。

## What Changes

- `||` 降到 `+/-` 之下、比较之上（与 PG 一致）。
- `concat_ws(sep, ...)`、`quote_literal(text)`、`to_date(text, format)`（`YYYYMMDD`/`YYYY-MM-DD`）。
- `format()` 子集：`%s`、`%I`、`%L`、`%%`、`%n$s` 位置参数；错误码 `22023`。
- `%I` 仅对需要引用的标识符加双引号。

## Impact

- 受影响 capability：`sql-core`。
- `concat`/`concat_ws`/`format` 对布尔使用 `true`/`false`；NULL 规则见 spec。
