# Proposal: m5f-merge

## Why

PLAN 把 `MERGE` 列在 M3/M5 的语法矩阵里（Oracle 风格的企业特性）。当前用户只能写
`INSERT ... ON CONFLICT` 或「先查后改」，做不了「一条语句把源数据同步进目标表」的典型 ETL/同步场景。
M5 的「复杂业务 schema 可迁移」也常依赖 `MERGE`。

## What Changes

- 新增 `MERGE INTO target [AS t] USING source [AS s] ON condition
  WHEN MATCHED THEN UPDATE SET col = expr, ...
  WHEN NOT MATCHED THEN INSERT [(columns)] VALUES (...)`。
- `source` 支持表与派生表（子查询）；`ON` 与赋值表达式可同时引用目标别名与源别名。
- 目标行来自全表扫描；源行逐行匹配；匹配到多行时按 SQL 标准返回 `21000`（`MERGE` 不能重复影响同一行）。
- 更新复用 `UPDATE` 的完整校验路径（NOT NULL、CHECK、唯一、外键、RLS、索引维护、级联传播）；
  插入复用 `INSERT` 的路径（默认值、约束、外键、RLS）。
- 权限：`WHEN MATCHED` 需要 `UPDATE`，`WHEN NOT MATCHED` 需要 `INSERT`。
- 新增 `crates/dayudb/tests/merge.rs`。

**明确不做**：

- `WHEN NOT MATCHED BY SOURCE`、`WHEN MATCHED AND <condition>`、`RETURNING`、`MERGE ... OUTPUT`。
- 源侧索引/连接优化：当前对每个源行扫描目标表，O(n·m)。

## Capabilities

### New Capabilities

- `merge`：`MERGE` 的语法、匹配语义、约束校验与权限要求。

## Impact

- 语法：新增 `Statement::Merge` 与 `MergeWhen`。
- 执行：新增 `merge`，内部复用 `update_child_row` 与 `insert`。
- 性能：源行 × 目标行扫描；大表同步需要先做索引（记录在 M7 优化项）。
