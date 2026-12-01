# Proposal: 注释、数据库权限与角色重命名

## Why

`create_role`/`dependency` 使用 `COMMENT ON`、`shobj_description`、`GRANT ... ON DATABASE`
与 `ALTER ROLE ... RENAME`。此前这些语句要么语法失败，要么注释永远为 NULL。

## What Changes

- `COMMENT ON <kind> <name> IS '...'|NULL`，空串等同删除；注释存 `!cat/cmt/<kind>:<name>`。
- `shobj_description`/`obj_description`/`col_description` 从注释表读取。
- `GRANT ... ON DATABASE/SCHEMA` 接受并作为空操作；`WITH GRANT OPTION` 接受（表级仍不持久化）。
- `CREATE/DROP DATABASE` 单库模式下做 CREATEDB/超级用户权限检查后空操作。
- `ALTER ROLE ... RENAME TO` 迁移角色键。

## Impact

- 受影响 capability：`sql-core`、`storage-engine`。
- 多数据库仍未实现；数据库级授权不持久化。
