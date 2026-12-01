# Spec Delta

## ADDED Requirements

### Requirement: 会话关键字与注释描述

`current_user`、`session_user`、`user`、`current_role`、`current_schema`、
`current_database`、`current_catalog` MUST 支持无括号写法。
`shobj_description`/`obj_description`/`col_description` MUST 可调用并返回 NULL（无注释存储）。

#### Scenario: 无括号 current_user

- **WHEN** 执行 `SELECT current_user`
- **THEN** 返回当前会话用户

#### Scenario: 注释描述

- **WHEN** 执行 `SELECT shobj_description(1, 'pg_authid') IS NULL`
- **THEN** 返回 true
