# Proposal: 数组 CAST 保留数组文本

## Why

`'{}'::int[]`、`'{1,2}'::int[]` 是上游测试和 ORM 的常见写法。此前解析器接受 `[]` 后缀
但丢弃它，随后按元素类型转换，导致 `invalid input syntax for bigint: {}`。

## What Changes

- `CastType` 记录 `array` 标记；`cast_type` 从类型后缀写入。
- 数组 CAST 在运行期保留文本数组表示（`{}`、`{1,2}`），不做元素解析。
- 可用于 `VARIADIC` 与 `unnest`；数组仍不能作为列类型存储。

## Impact

- 受影响 capability：`sql-core`。
- 不改变数组列类型限制；`ARRAY` 运算符仍未实现。
