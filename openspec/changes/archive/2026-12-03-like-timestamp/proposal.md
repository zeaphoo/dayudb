# Proposal: CREATE TABLE LIKE 与 to_timestamp（A2/A4 部分）

## Why

迁移脚本常用 `CREATE TABLE ... (LIKE source)`；时间测试使用 `to_timestamp`。

## What Changes

- `CREATE TABLE ... (LIKE source, ...)` 复制源表列定义（不含默认值/约束/索引）；
- `to_timestamp(seconds)` 与 `to_timestamp(text, format)`（`YYYYMMDD`/`YYYY-MM-DD`/
  `YYYY-MM-DD HH24:MI:SS`）。

## Impact

- 受影响 capability：`sql-core`。
- `LIKE ... INCLUDING` 仍忽略选项；`to_timestamp` 不覆盖完整格式掩码。
