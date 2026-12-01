# Proposal: A4 格式化与 A8 诊断/GUC

## Why

报表与 ORM 需要数字 `to_char` 和更多日期掩码；客户端工具需要 `SET enable_*` 等
规划器 GUC 可被接受并 `SHOW`，同时 `EXPLAIN` 输出更多可读信息。

## What Changes

- A4：数字 `to_char` 常用模式；`to_date`/`to_timestamp` 支持常见日期/时间掩码。
- A8：`enable_*`、`parallel_*`、`vacuum_cost_*`、`jit*`、`constraint_exclusion` 接受并
  `SHOW`，文档标注不改变实际计划；未知 `enable_*` 仍 `42704`。
- A8：`EXPLAIN` 增加 `Filter`、`Sort Key`、`Group Key`、`Hash Cond`、`Limit` 信息。

## Impact

- 受影响 capability：`sql-core`。
- 规划器 GUC 不承诺执行效果；查询计划选择仍由现有代价模型决定。
