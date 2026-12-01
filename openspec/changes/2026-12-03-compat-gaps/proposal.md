# Proposal: 兼容性缺口收敛计划

## Why

PG 回归的失败已从“类型/语法缺失”转为大量级联与回归专用特性；继续按单条报错补功能会
没有终点。需要把缺口分为产品兼容（A）、回归专用冻结（B）、harness 差异（C），并按
固定顺序逐项关闭。

## What Changes

- 新增 `docs/ecosystem/pg-compat-gaps.md`：基线、错误类、A/B/C 清单、6 步计划、停止规则。
- 明确全量 PG 回归不设“全绿”目标；产品门禁仍是 `scripts/ci` + `tests/compat/` 客户端脚本。

## Impact

- 只做规划，不改代码；后续每项 A 类独立 change。
