# Proposal: m5d-row-security

## Why

M5c 让 dayudb 有了角色与表级权限：能限制「谁能访问哪张表」，但无法限制「谁能看哪些行」。
多租户、按部门隔离、软删除可见性这些业务都要求行级安全（RLS），M5 验收也把 RLS 列为必过项。
权限体系已经就位（角色、属主、会话身份），RLS 可以直接建立在它上面。

## What Changes

- 表级开关：`ALTER TABLE t ENABLE | DISABLE ROW LEVEL SECURITY`、
  `ALTER TABLE t FORCE | NO FORCE ROW LEVEL SECURITY`（`FORCE` 让属主也受策略约束）。
- 策略：`CREATE POLICY name ON t [AS PERMISSIVE | RESTRICTIVE]
  [FOR ALL | SELECT | INSERT | UPDATE | DELETE] [TO role [, ...]]
  [USING (expr)] [WITH CHECK (expr)]`、`DROP POLICY [IF EXISTS] name ON t`。
- 语义：`PERMISSIVE` 策略之间为 OR，`RESTRICTIVE` 之间为 AND，两组之间再 AND；
  `SELECT`/`DELETE` 用 `USING`，`INSERT` 用 `WITH CHECK`，`UPDATE` 用 `USING` 选行 + `WITH CHECK` 校验新行。
- 生效范围：`SELECT`、`INSERT`、`UPDATE`、`DELETE`；启用 RLS 但没有任何可用策略时默认拒绝所有行。
- 例外：超级用户始终绕过；属主默认绕过，除非 `FORCE ROW LEVEL SECURITY`。
  外键级联等内部维护路径按表属主身份执行，不受策略限制（与 PostgreSQL 的 RI 触发器一致）。
- 元数据：`pg_policy` 返回真实策略，`pg_class.relrowsecurity` / `relforcerowsecurity` 反映开关，
  新增 `pg_policies` 兼容视图。
- 新增 `crates/dayudb/tests/m5d.rs`。

**明确不做**：

- `ALTER POLICY`、策略表达式中的子查询（子查询按 SQL 层通用能力处理，不额外限制但也不优化）。
- 泄漏证明（`leakproof`）函数标记、`SET ROLE` 下的策略切换。
- 视图与安全屏障视图（`security_barrier`）。

## Capabilities

### New Capabilities

- `row-level-security`：行级安全开关、策略定义与组合、DML 生效规则、元数据投影。

## Impact

- 磁盘格式：`Table` 编码版本 5 → 6（追加 RLS 开关与策略段，只追加）。
- 性能：策略表达式按行求值；启用 RLS 的表每行多一次表达式求值，未启用的表零开销。
- 兼容性：新表默认关闭 RLS，既有行为不变；`pg_policy` 从空集变为真实行。
- 风险：策略求值若与权限检查脱节会造成越权读取；用「非属主 + 无策略 = 0 行」的默认拒绝兜底。