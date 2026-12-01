# Proposal: 无括号会话关键字与注释描述函数

## Why

上游权限测试写 `SELECT current_user`（无括号）与 `shobj_description(...)`；
此前前者被当作列、后者报函数不存在。

## What Changes

- `current_user`/`session_user`/`user`/`current_role`/`current_schema`/`current_database`/
  `current_catalog` 支持无括号关键字写法；
- `shobj_description`/`obj_description`/`col_description` 返回 NULL（当前不存储注释）。

## Impact

- 受影响 capability：`sql-core`。
- 注释本身仍不持久化；`COMMENT ON ...` 仍未支持。
