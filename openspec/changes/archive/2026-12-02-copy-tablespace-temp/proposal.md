# Proposal: 服务端文件 COPY、TABLESPACE、TEMP、schema 授权与表级 SET

## Why

`test_setup` 与上游回归还卡在这些“物理/会话层”语句上：

- `COPY onek FROM '/path'`（服务端文件 COPY）；
- `CREATE TABLESPACE` / `SET allow_in_place_tablespaces` / `TABLESPACE` 子句；
- `CREATE TEMP TABLE`；
- `GRANT ALL ON SCHEMA` / `ON ALL TABLES IN SCHEMA`；
- `ALTER TABLE ... SET/RESET (...)`、`SET TABLESPACE`、`CLUSTER ON`。

## What Changes

- 服务端文件 `COPY t [(cols)] FROM|TO '<path>' [WITH (...)]`：文本格式，
  `DELIMITER`/`NULL`/`HEADER`/`FORMAT text`；仅超级用户；文件错误 `58P01`。
- `CREATE/DROP TABLESPACE`、`TABLESPACE` 子句：接受为空操作（单设备，无物理放置）。
- `CREATE TEMP/TEMPORARY TABLE`：按普通表处理（无会话级隔离，文档标注）。
- `GRANT/REVOKE ... ON SCHEMA`、`ON ALL TABLES IN SCHEMA`：单 schema 下空操作。
- `ALTER TABLE ... SET/RESET (...)`、`SET TABLESPACE`、`SET LOGGED/UNLOGGED`、
  `CLUSTER ON`：接受为空操作。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：TEMP/TABLESPACE 语义为近似（文档标注）；COPY 文件需要超级用户。
