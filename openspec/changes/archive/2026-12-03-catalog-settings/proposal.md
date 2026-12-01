# Proposal: current_setting 与权限反查（A3.2）

## Why

psql/ORM 反射使用 `current_setting`、`has_table_privilege` 等；此前缺失导致反射查询失败。

## What Changes

- `ExecContext` 保存会话参数快照，每条语句执行前从 Session 同步；
- `current_setting(name[, missing_ok])`；
- `has_table_privilege`（真实权限判定），`has_schema/database/function_privilege`（近似）。

## Impact

- 受影响 capability：`sql-core`。
- schema/database/function 权限仍为近似值；表权限按 owner/grant 判定。
