# Proposal: INSERT ... SELECT

## Why

`INSERT INTO t SELECT ...` 目前返回 `42601: expected VALUES`。迁移脚本、归档作业、
ORM 的批量写入都会用它；缺这一条意味着只能把数据拉到客户端再逐行插入。

## What Changes

- `INSERT INTO t [(cols)] SELECT ...`：先执行源查询并物化，再按位置写入目标列。
- 列数不匹配 `42601`；类型不匹配沿用写入路径的 `42804`/`22001`/`22003`。
- 目标列缺省时按表列顺序映射；`DEFAULT` 仍可用于省略列。
- `ON CONFLICT`、`RETURNING`、identity 规则（`ALWAYS` / `OVERRIDING`）与 `VALUES` 行为一致。
- 源查询受 RLS 与 SELECT 权限约束；自引用 `INSERT INTO t SELECT * FROM t` 先物化源，
  MUST NOT 读到本次写入的行。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：新增语法，无破坏。
