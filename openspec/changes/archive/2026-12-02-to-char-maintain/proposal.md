# Proposal: `to_char` 日期时间子集与 MAINTAIN 权限

## Why

上游视图/时间测试使用 `to_char(date,'Mon')` 等模式；权限测试使用 `MAINTAIN` 权限。
此前 `to_char` 不存在，`MAINTAIN` 在 `GRANT` 中报未知权限。

## What Changes

- `to_char(date/time/timestamp, pattern)` 支持常用日期时间 token；
- `GRANT/REVOKE ... MAINTAIN` 接受但暂不持久化；
- `ALTER ROLE` 接受 CONNECTION LIMIT/VALID UNTIL/IN ROLE/ROLE/ADMIN；`RESET SESSION AUTHORIZATION`。

## Impact

- 受影响 capability：`sql-core`。
- 数字 `to_char` 与复杂格式（`FM` 之外的修饰符）仍未实现。
