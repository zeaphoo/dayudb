# Design: m5d-row-security

## Context

M5c 之后已有：会话身份（`ExecContext.user`）、属主（`Table.owner`）、表级权限
（`require_privilege`）、超级用户判定（`is_superuser`）。表的读取入口有两个：

- `load_relation`（`exec.rs`）负责所有 `SELECT`/子查询/join 的基表读取，把行装进 `Relation`。
- `insert` / `update` / `delete` 各自 `scan_rows` 后逐行处理。

RLS 需要对「读取」与「写入校验」分别挂载谓词。

## Goals / Non-Goals

**Goals:**

- `ENABLE ROW LEVEL SECURITY` + 策略能按角色过滤 `SELECT`/`UPDATE`/`DELETE` 的行，
  并按 `WITH CHECK` 拦截非法 `INSERT`/`UPDATE`。
- 策略组合语义与 PostgreSQL 一致（permissive OR、restrictive AND）。
- 开关与策略可查询、可持久化、可随表删除。
- 未启用 RLS 的表零额外开销。

**Non-Goals:**

- `ALTER POLICY`、`leakproof`、安全屏障视图、`SET ROLE` 下的身份切换。
- 把策略下推到索引/优化器（当前按行过滤）。

## Decisions

### D1. RLS 状态与策略存进 `Table`

```rust
pub struct Table {
    // ...
    pub row_security: bool,
    pub force_row_security: bool,
    pub policies: Vec<Policy>,
}
```

编码版本 5 → 6，追加：`u8 row_security | u8 force | u16 policy_count | 策略段`。
策略段每个字段为：名字、命令 tag、`u8 permissive`、角色列表、`USING` 文本（可空）、
`WITH CHECK` 文本（可空）。旧版本读出默认关闭、策略为空。

### D2. 生效判定集中在一个函数

```rust
fn row_policy(tx, ctx, table, command) -> Result<Option<RowPolicy>>
```

- 未开启 RLS → `None`（完全跳过，零开销）。
- 超级用户 → `None`。
- 属主且未 `FORCE` → `None`。
- 其余情况返回 `Some(RowPolicy)`，即使策略集为空——此时按「默认拒绝」处理。

`RowPolicy` 持有已解析的 `permissive` / `restrictive` 两个 `Vec<Expr>`（按命令与角色过滤后的）。

### D3. 组合规则

```
允许 = (任意 permissive 为真) AND (所有 restrictive 为真)
```

- 没有任何 permissive 策略 → 全部拒绝（PostgreSQL 行为）。
- `USING` 缺失视为恒真；`WITH CHECK` 缺失视为恒真。
- `FOR ALL` 策略同时参与四种命令；具体命令策略与 `FOR ALL` 一起参与组合。
- `TO` 为空（PUBLIC）对所有人生效；否则只有列出的角色（当前只按会话用户名精确匹配）。

### D4. 挂载点

| 路径 | 处理 |
| --- | --- |
| `load_relation` 基表分支 | 读取行后按 `SELECT` 策略过滤 `rows` 与 `keys` |
| `insert` | 写入前按 `INSERT` 的 `WITH CHECK` 校验每一行 |
| `update` | 先按 `UPDATE` 的 `USING` 过滤候选行，再按 `WITH CHECK` 校验新值 |
| `delete` | 按 `DELETE` 的 `USING` 过滤候选行 |

外键级联（`enforce_parent_change`）、`TRUNCATE`、索引维护等内部路径不挂策略：
它们要么由属主/超级用户触发，要么属于完整性维护，与 PostgreSQL 的 RI 触发器一致。

策略表达式用 `parser::parse_expression` 解析，复用现有 `eval` 与 `Env`，因此支持列引用、
比较、`AND/OR/NOT`、`IS NULL` 等已有表达式能力。

### D5. 元数据

- `pg_policy`：`polname`、`polrelid`、`polcmd`（`r`/`a`/`w`/`d`/`*`）、`polpermissive`、
  `polroles`、`polqual`、`polwithcheck`。
- `pg_class.relrowsecurity` / `relforcerowsecurity` 反映真实开关。
- 新增 `pg_policies` 视图（psql 与 ORM 常用），列：`schemaname`、`tablename`、`policyname`、
  `permissive`、`roles`、`cmd`、`qual`、`with_check`。

## Risks / Trade-offs

- [默认拒绝导致「开了开关但忘了建策略」查不到数据] → 与 PostgreSQL 一致，文档明确。
- [按行求值策略的 CPU 开销] → 仅对启用 RLS 且非属主的查询生效；未启用零开销。
- [策略表达式引用不存在的列] → 求值时报 `42703`，错误直接冒泡给客户端，不静默放行。
- [内部级联路径不挂策略] → 与 PG 的 RI 行为一致，写进 `docs/compatibility.md`。