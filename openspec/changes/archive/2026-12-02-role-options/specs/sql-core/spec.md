# Spec Delta

## ADDED Requirements

### Requirement: 角色选项与 SESSION AUTHORIZATION

角色 MUST 持久化 `superuser`、`login`、`createrole`、`createdb`；旧版角色记录 MUST
向后解码（缺失字段按 false）。`CREATE/ALTER ROLE` MUST 接受 REPLICATION/BYPASSRLS 等
选项（可无执行语义）。`CREATEROLE` 用户 MUST 可执行角色 DDL。
`SET SESSION AUTHORIZATION role|DEFAULT` MUST 切换当前会话用户；未知角色 MUST `42704`。

#### Scenario: 角色 DDL

- **WHEN** 执行 `CREATE ROLE r REPLICATION BYPASSRLS CREATEDB LOGIN` 与 `ALTER ROLE r SUPERUSER`
- **THEN** 角色存在且可登录；`SET SESSION AUTHORIZATION r` 后 `current_user()` 为 `r`

#### Scenario: CREATEROLE 权限

- **WHEN** 当前用户只有 `CREATEROLE` 而没有 `SUPERUSER`
- **THEN** 仍可创建、修改、删除角色

#### Scenario: 未知角色

- **WHEN** 执行 `SET SESSION AUTHORIZATION missing_role`
- **THEN** 返回 `42704`
