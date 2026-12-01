# Proposal: PG 兼容小项批 2

## Why

`pg-report` 的剩余差异里有不少是低风险、可独立验证的语法/类型细节：
嵌套块注释、`POSITION(x IN y)`、`DELETE` 别名、函数输出列名、布尔输入集合、
`boolean::text`、`TEXT || 非文本`。补齐后能减少语句级噪声，便于聚焦真正的语义差异。

## What Changes

- 块注释支持嵌套（PG 语义）。
- `POSITION(needle IN haystack)` 语法，内部转为 `position(haystack, needle)`。
- `DELETE FROM t [AS] alias`：过滤条件用别名解析；指定别名后引用原表名报 `42P01`
  并带 PG 风格 HINT。
- 未显式起别名时，函数表达式输出列名取函数名（`char_length`、`count` 等）。
- 布尔文本输入接受 PG 的 `t/tr/tru/true`、`f/fa/fal/fals/false`、`y/ye/yes`、`n/no`、
  `on`、`of/off`、`1/0`；整数显式转布尔；`booleq`/`boolne`。
- `boolean::text` 输出 `true`/`false`；`||` 在一侧为 TEXT 时把另一侧转文本。

## Impact

- 受影响 capability：`sql-core`。
- 不新增存储格式；`DELETE`/`SELECT` 结果列元数据更接近 PG。
