# Proposal: 分区裁剪（partition pruning）

## Why

父表上的 `SELECT`/`UPDATE`/`DELETE` 会扫描**所有**子表（`docs/sql-surface.md` 标注「无裁剪」）。
分区表的意义就是少读数据；不裁剪时性能与单表相同甚至更差，包线（1–50 GB）下会直接卡死。

## What Changes

- 单表父表查询带 `WHERE` 时，从过滤条件里提取**分区键**上的约束，跳过不可能命中的子表：
  - `=` / `IN (...)`：RANGE 用边界判定、LIST 用取值集合判定；
  - `<`/`<=`/`>`/`>=`（`AND` 组合成区间）：RANGE 用 `[from, to)` 与过滤区间求交；
  - LIST 分区遇到只给区间的过滤时保守保留。
- 过滤条件里出现 `OR`/`NOT` 且涉及分区键时**不裁剪**（保守优先，绝不少读）。
- 作用于：父表 `SELECT`、父表 `UPDATE`/`DELETE` 的子表循环。`COPY`/`TRUNCATE` 保持全量。

## Impact

- `crates/dayudb-sql/src/exec.rs`（`ExecContext.partition_prune` + 裁剪判定）、
  `docs/sql-surface.md`、`docs/compatibility.md`。
- 无存储/目录格式变化；未识别的条件一律不裁剪。
