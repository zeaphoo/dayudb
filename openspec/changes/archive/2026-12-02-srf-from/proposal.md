# Proposal: `FROM generate_series` 与嵌套 SRF 参数

## Why

`generate_series` 已在投影中可用，但 `FROM generate_series(...)` 仍返回空关系，
嵌套 SRF 参数（`generate_series(1, generate_series(1,3))`）会报函数不存在。
上游 `tsrf` 的前半部分因此无法执行。

## What Changes

- `FromItem::Function` 保留参数；`FROM generate_series(...)` 逐值返回行，列名取别名/函数名。
- `FROM unnest(array)` 逐元素返回行。
- 投影中的 SRF 参数递归展开：多个 SRF 参数按位置 zip，标量参数广播。
- `FROM` 中嵌套 SRF 明确返回 `0A000`（与 PG 文案一致）。
- 未知表函数返回 `42883`，不再静默返回空关系。

## Impact

- 受影响 capability：`sql-core`。
- 多个顶层 SRF 的 ProjectSet 交错顺序仍与 PG 有差异；聚合/HAVING 中的 SRF 仍未支持。
