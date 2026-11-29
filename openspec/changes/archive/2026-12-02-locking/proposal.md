# Proposal: 行锁等待策略与 LOCK TABLE

## Why

`FOR UPDATE` 只支持阻塞等待，缺少 `NOWAIT` / `SKIP LOCKED`——队列式消费
（`SELECT ... FOR UPDATE SKIP LOCKED`）无法实现。`LOCK TABLE` 仍是 `42601`，
迁移脚本与维护窗口需要它。

## What Changes

- `FOR UPDATE|SHARE [OF t] [NOWAIT | SKIP LOCKED]`：`NOWAIT` 冲突返回 `55P03`；
  `SKIP LOCKED` 跳过已锁行；持有到事务结束。
- `SKIP LOCKED` 与 `LIMIT` 组合时先取全量、跳过、再截断（PG 语义）。
- `LOCK [TABLE] t[, ...] IN <mode> MODE [NOWAIT]`：8 种模式映射为共享/排他两类，
  事务外 `25P01`，`NOWAIT` 冲突 `55P03`。
- 修复 `ORDER BY` 后行键与行未同步重排的问题（否则 `FOR UPDATE` 会锁错行）。

## Impact

- 受影响 capability：`transaction-isolation`。
- 兼容性：新增语法；`ORDER BY` 排序现在保持行键对齐（修复潜在错误）。
- 限制：表锁模式兼容矩阵简化；`OF t` 仅对单表查询有意义。
