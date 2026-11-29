# Proposal: 类型语义执行约束（Option A）

## Why

`docs/type-mapping.md` 现在写着“声明类型不改变语义”：`VARCHAR(5)` 接受任意长度、
`CHAR(5)` 不补空格、`SMALLINT` 不做 16 位范围检查。于是同一个 schema 在 PostgreSQL 下
会报错或截断的数据，在 dayudb 里能写进去；迁移完成后才发现数据已经越界。

路线图（`2026-12-01-roadmap`）已决策 **Option A：执行约束**。这是阶段 1 唯一明确标记
BREAKING 的变更。

## What Changes

- 写入时按列的声明类型校验：`VARCHAR(n)`/`CHAR(n)` 超长 `22001`；`SMALLINT`/`INTEGER`
  越界 `22003`；`REAL` 超出 f32 范围 `22003`；`NUMERIC(p,s)` 沿用既有舍入与溢出检查。
- `CHAR(n)` 存储时去掉尾随空格（超过 n 报错）。
- 显式 `CAST` 按 PostgreSQL 语义：转 `VARCHAR(n)`/`CHAR(n)` 截断、不报错；
  转 `SMALLINT`/`INTEGER`/`REAL`/`NUMERIC(p,s)` 做范围检查。
- 为此把 typmod 带进 `Expr::Cast`（此前解析后丢弃，`CAST(x AS VARCHAR(5))` 实际没有长度信息）。
- 旧数据读取不受影响：越界值仍可读、可导出，只有在写入/转换时才校验。

## Impact

- 受影响 capability：`sql-core`（新增 3 条 requirement）。
- 代码：`dayudb-sql` 的 parser/AST/exec。
- 兼容性：**BREAKING**。依赖“声明了但不管”的写入会开始报错；
  `docs/type-mapping.md`、`docs/compatibility.md`、`docs/sql-surface.md` 同步更新，
  并给出一段迁移说明（先修数据，再迁 schema）。
- 已知偏离：`CHAR(n)` 不补空格（PG 会补齐并忽略尾随空格比较）；见 design §6。
