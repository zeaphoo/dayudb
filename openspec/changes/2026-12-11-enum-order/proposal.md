# Proposal: 枚举的排序语义 + `ALTER TYPE ... ADD/RENAME VALUE`

## Why

枚举列目前存 TEXT：写入校验（成员判断）已有，但**排序与比较按字典序**，而 PG 按枚举的
定义顺序（`pg_enum.enumsortorder`）。`ORDER BY status` / `status > 'pending'` 会得到与 PG
不同的结果——属于"静默读错"。另外迁移脚本最常用的 `ALTER TYPE ... ADD VALUE` 直接报
`42601`。

## What Changes

- 语句级枚举顺序表（`enum name → labels` 有序）：会话在 schema 变化后重新加载；
  每条语句内不做目录访问。
- `ORDER BY` 枚举列（含别名/`CAST`）按键值在定义顺序里的排名排序；
- `<`/`<=`/`>`/`>=` 两侧只要有一侧是枚举列，同样按排名比较；
- 新增 `ALTER TYPE <t> ADD VALUE [IF NOT EXISTS] 'label' [BEFORE|AFTER 'label']` 与
  `ALTER TYPE <t> RENAME VALUE 'old' TO 'new'`；
- `pg_enum.enumsortorder` 已按定义顺序输出（无需改动）。

## Impact

- `crates/dayudb-sql`（parser/ast/exec/Session）、`docs/sql-surface.md`、
  `docs/compatibility.md`。无存储格式变化（标签仍是 TEXT，顺序由目录提供）。
