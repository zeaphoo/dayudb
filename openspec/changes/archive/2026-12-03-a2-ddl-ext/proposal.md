# Proposal: DDL 迁移扩展（A2 续）

## Why

迁移工具还会用 `ADD COLUMN ... PRIMARY KEY/UNIQUE`、主键列类型变更、`LIKE INCLUDING`、
`NOT VALID`/`VALIDATE CONSTRAINT`；这些路径不能只报“不支持”。

## What Changes

- `ADD COLUMN ... PRIMARY KEY/UNIQUE`：回填后加约束，复用行键重写。
- 主键列 `ALTER COLUMN ... TYPE [USING]`：重写主键行键并重建索引。
- `CREATE TABLE ... LIKE ... INCLUDING DEFAULTS/INDEXES`：复制默认值、索引、主键/唯一约束；
  其他选项明确 `0A000`。
- `CHECK`/`FOREIGN KEY ... NOT VALID` 与 `VALIDATE CONSTRAINT`；表元数据 v11 记录未校验约束，
  v10 向后解码为已校验。

## Impact

- 受影响 capability：`sql-core`。
- 表元数据版本 10 → 11，仅追加两个未校验约束名列表。
- 非空表 PK/类型变更仍为 O(rows)，持表锁。
