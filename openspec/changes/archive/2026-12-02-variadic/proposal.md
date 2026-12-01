# Proposal: `VARIADIC` 数组参数

## Why

上游 `text`/`format` 测试使用 `format('%s, %s', VARIADIC array['Hello','World'])`、
`concat(VARIADIC array[1,2,3])`。此前解析器不接受 `VARIADIC`，整个语句报语法错误。

## What Changes

- 解析 `VARIADIC array_expr` 为 `Expr::Variadic`；
- 调用标量函数前把数组展开为普通参数；NULL 数组展开为零个参数；
- `FROM` 表函数的参数不接受 `VARIADIC`（明确报错）。

## Impact

- 受影响 capability：`sql-core`。
- `format` 的宽度/精度修饰符与 `string_agg` 仍不支持。
