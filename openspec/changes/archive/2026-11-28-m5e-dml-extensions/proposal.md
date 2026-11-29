# Proposal: m5e-dml-extensions

## Why

PLAN 的 M3 能力矩阵里就包含 `INSERT ... ON CONFLICT` 与 `RETURNING`，但一直没实现。
缺了它们，典型业务写法全部走不通：

- upsert（「存在就更新、不存在就插入」）需要先 `SELECT` 再 `INSERT/UPDATE`，并发下还会冲突；
- 插入后拿主键/默认值只能再查一次，且无法在一条语句里拿到；
- 迁移脚本与 ORM 大量依赖 `RETURNING id`。

M5 的「复杂业务 schema 可迁移」也依赖这两条语句。

## What Changes

- `RETURNING [* | expr [AS alias], ...]` 支持 `INSERT` / `UPDATE` / `DELETE`：
  返回受影响的行，列名与类型按表达式推断，`*` 展开为表全部列。
- `INSERT ... ON CONFLICT [(columns)] DO NOTHING`：冲突行跳过，不报错。
- `INSERT ... ON CONFLICT [(columns)] DO UPDATE SET col = expr [WHERE expr]`：
  冲突时更新已有行；赋值表达式可以引用目标表现有列（`t.col`）与新行（`excluded.col`）；
  `WHERE` 不满足时跳过该行。
- 冲突判定覆盖主键、唯一约束与唯一索引；`DO UPDATE` 复用普通 `UPDATE` 的校验路径
  （NOT NULL、CHECK、唯一性、外键、行级安全、索引维护）。
- 未指定 `ON CONFLICT` 时保持原行为（`23505`）。
- 新增 `crates/dayudb/tests/m5e.rs`。

**明确不做**：

- `MERGE`（需要独立的源关系与匹配语义，单独立 change）。
- `ON CONFLICT ON CONSTRAINT name` 的按约束名指定（列推断已覆盖绝大多数场景）。
- `RETURNING` 中引用 `OLD`/`NEW` 伪表。

## Capabilities

### New Capabilities

- `dml-extensions`：`RETURNING` 与 upsert 的语法、冲突判定、校验与原子性。

## Impact

- 语法：AST 中 `Insert`/`Update`/`Delete` 增加 `returning` 字段，`Insert` 增加 `on_conflict`。
- 执行：`INSERT` 冲突时改为「跳过/更新已有行」，不再直接报错；更新路径复用 `UPDATE` 的校验与索引维护。
- 兼容性：psql/JDBC 的 `INSERT ... RETURNING` 现在能直接拿到结果集。
- 风险：`DO UPDATE` 若漏掉唯一性/CHECK 校验会写出脏数据；因此强制复用 `update_child_row`。