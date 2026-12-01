# Proposal: 多 schema 收敛（A1）

## Why

`schema.table`、`search_path` 与 schema rename 是多 schema ORM/迁移脚本的基础；
旧实现只支持少量 DDL，且 `public`/`main` 与裸名是三套键，解析顺序不完整。

## What Changes

- 规范名：`public`/`main` → 裸名；默认 `search_path` 改为 `"$user", public`；
  `SET search_path` 接受不存在 schema 与空路径；未限定读/写按路径解析。
- 所有已支持对象（表/视图/物化视图/序列/索引/类型/函数）共用 schema 规范名。
- `ALTER SCHEMA ... RENAME`：迁移行、索引、rowid、统计、注释、授权、触发器、
  外键、分区、视图、物化视图、序列、类型、函数，并重写 SQL/默认值中的限定名。
- `ALTER TABLE ... SET SCHEMA` 支持非空表。
- `CREATE SCHEMA AUTHORIZATION role`；`DROP SCHEMA` 覆盖更多对象类型。
- `pg_namespace`/`pg_class.relnamespace`/`pg_tables.schemaname` 等动态反映 schema。

## Impact

- 受影响 capability：`sql-core`。
- 磁盘格式不变；rename 是同一事务内的键搬移，耗时为 O(rows)。
- `main` 保留读兼容别名，但不再出现在默认路径/catalog。
