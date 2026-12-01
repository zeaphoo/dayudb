# Proposal: GROUP 作为 ROLE 别名

## Why

上游 `dependency` 使用 `CREATE GROUP`、`DROP GROUP`、`GRANT ... TO GROUP`。dayudb 的
角色模型没有独立组概念，GROUP 可以安全地映射为无 LOGIN 的 ROLE。

## What Changes

- `CREATE GROUP name` 等价 `CREATE ROLE name`（无 LOGIN）；
- `DROP GROUP name` 等价 `DROP ROLE name`；
- `GRANT/REVOKE` 的 grantee 支持 `GROUP` 关键字。

## Impact

- 受影响 capability：`sql-core`。
- 不实现组成员关系（`ALTER GROUP ... ADD USER`）。
