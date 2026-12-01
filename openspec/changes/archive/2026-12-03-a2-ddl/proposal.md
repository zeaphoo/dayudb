# Proposal: DDL 迁移能力（A2）

## Why

迁移工具需要在不重建表的情况下增删主键、约束、列与列类型，并能在非空表上
安全重写行键和索引。

## What Changes

- 非空表 `ALTER TABLE ... ADD PRIMARY KEY`：校验 NULL/唯一性，重写 rowid 行键为主键行键，
  重建索引；`DROP CONSTRAINT <pkey>` 反向重分配 rowid，外键依赖支持 `CASCADE`。
- `ADD/DROP COLUMN IF [NOT] EXISTS`、`RENAME CONSTRAINT`、`VALIDATE CONSTRAINT`。
- `ALTER COLUMN ... TYPE ... USING expr`：旧类型解码、表达式转换、重写行并重建索引。
- `CREATE TABLE ... LIKE` 的 `INCLUDING/EXCLUDING` 选项明确 `0A000`，不再静默忽略。

## Impact

- 受影响 capability：`sql-core`。
- 主键变更按行重写，O(rows)，持表锁；失败事务回滚。
- 表元数据格式不变。
