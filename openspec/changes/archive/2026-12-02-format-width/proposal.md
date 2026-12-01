# Proposal: `format` 宽度/精度与聚合参数

## Why

上游 `text` 使用 `format('>>%10s<<', ...)`、`%-10s`、`%2$*1$L`、`%.3s`
以及 `format(string_agg(...), VARIADIC array_agg(...))`；此前宽度/精度报
“unrecognized type specifier”，聚合嵌套在标量函数参数中也不会被收集。

## What Changes

- `format` 支持位置参数、`-`/`0` 标志、宽度（数字或 `*`）、精度（`.n` 或 `.*`）。
- 宽度为 NULL 时按无宽度处理；负宽度左对齐。
- 聚合收集/求值递归进入 `Expr::Variadic` 与非聚合函数参数，支持 `format(string_agg(...))`。

## Impact

- 受影响 capability：`sql-core`。
- 不支持 `format` 的 `%c`/`%t` 等未文档化类型；`0` 标志目前仅接受，按空格填充。
