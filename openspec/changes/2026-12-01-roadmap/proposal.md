# Proposal: roadmap

## Why

旧 `PLAN.md`（已归档到 `docs/archive/PLAN-2026-11.md`）是 R0–R7 的历史勾选记录：
它混着已完成、已冻结、未验证的条目，回答不了「下一步为什么做、做到什么算完成」。
2026-11 的 23 个在途 change 已全部归档、spec delta 已合并进 `openspec/specs/`，
现在需要一份以**结果**为导向的新路线图。

## What Changes

- 退役旧的 R0–R7 勾选式计划，改为**四支柱 × 三阶段**的路线图。
- 明确主路径：**W1 服务端 + 现有 PG 客户端/ORM**；W2 嵌入式 Rust 保留，但不作为 SQL 面扩张的驱动力。
- 明确目标工作负载包线（初值，待基准校准）：单机 1–50 GB、≤ 64 连接、短事务 OLTP、
  ≤ 3 表连接与带过滤的聚合。
- 明确**冻结清单**：窗口函数、`ARRAY` 列与数组运算符、递归 CTE、`pg_dump`/`pg_basebackup`、
  文件级物理拷贝、`SERIALIZABLE`/SSI、并行/向量化、列存、多数据库、Oracle 语法。
- 本 change **只做规划，不改系统行为**；每个工作项由后续独立 change 实施，并携带对应的 spec delta。

## Capabilities

### New Capabilities

（无；本 change 为 planning-only，`skip_specs: true`）

### Modified Capabilities

（无）

## Impact

- 文档：新增本路线图；`PLAN.md` 改为指针；旧计划归档。
- 后续每个工作项各自建立 change，例如 `SET` 白名单、schema 限定符、`SERIAL`、CTE、崩溃测试等。
- 已归档 change 的 spec 基线保持不动；本路线图不修改任何 spec。
