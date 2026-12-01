# Spec Delta

## ADDED Requirements

### Requirement: current_setting 与权限反查

`current_setting(name[, missing_ok])` MUST 返回当前会话参数；未知参数在
`missing_ok=true` 时返回 NULL，否则 `42704`。
`has_table_privilege([role,] table, privilege)` MUST 按超级用户/owner/grant 判定。
`has_schema_privilege`/`has_database_privilege`/`has_function_privilege` MUST 可调用
（当前为近似判定）。

#### Scenario: current_setting

- **WHEN** 执行 `current_setting('server_version')` 与 `current_setting('x', true)`
- **THEN** 返回 `16.0` 与 NULL

#### Scenario: 表权限

- **WHEN** 角色无 SELECT 时 `has_table_privilege` 返回 false，`GRANT SELECT` 后返回 true
- **THEN** 与权限表一致
