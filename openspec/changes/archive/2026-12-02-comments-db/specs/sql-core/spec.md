# Spec Delta

## ADDED Requirements

### Requirement: 注释与数据库权限

`COMMENT ON <kind> <name> IS <string>|NULL` MUST 持久化/删除注释；空串等同 NULL。
`shobj_description`/`obj_description`/`col_description` MUST 读取对应注释。
`GRANT ... ON DATABASE/SCHEMA` MUST 被接受（空操作）。`CREATE/DROP DATABASE` MUST
在无 CREATEDB 且非超级用户时返回 `42501`，否则为空操作。
`ALTER ROLE ... RENAME TO` MUST 迁移角色。

#### Scenario: 角色注释

- **WHEN** 执行 `COMMENT ON ROLE r IS 'hello'` 后查询 `shobj_description('r'::regrole,'pg_authid')`
- **THEN** 返回 `hello`；`COMMENT ... IS NULL` 后返回 NULL

#### Scenario: 数据库权限

- **WHEN** 无 CREATEDB 的角色执行 `CREATE DATABASE db`
- **THEN** 返回 `42501`；超级用户/CREATEDB 角色执行成功（空操作）
