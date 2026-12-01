# Spec Delta

## ADDED Requirements

### Requirement: 服务端文件 COPY 与物理对象空操作

`COPY t [(cols)] FROM|TO '<path>' [WITH (...)]` MUST 支持文本格式，识别
`DELIMITER`、`NULL`、`HEADER`、`FORMAT text`；仅超级用户可执行；文件打不开 MUST 返回 `58P01`。
`CREATE/DROP TABLESPACE`、建表/索引的 `TABLESPACE` 子句、`ALTER TABLE ... SET/RESET (...)`、
`SET TABLESPACE`、`CLUSTER ON` MUST 被接受并作为空操作。
`CREATE TEMP TABLE` MUST 被接受（按普通表处理）。
`GRANT/REVOKE ... ON SCHEMA` 与 `ON ALL TABLES IN SCHEMA` MUST 在单 schema 下被接受
（空操作）。

#### Scenario: COPY FROM 文件

- **WHEN** 执行 `COPY t FROM '/tmp/data.tsv'` 且文件为制表符分隔的文本
- **THEN** 行被写入，`\N` 解析为 NULL；非超级用户返回 `42501`

#### Scenario: COPY TO 文件

- **WHEN** 执行 `COPY t TO '/tmp/out.tsv'`
- **THEN** 文件按文本格式写出，NULL 写成 `\N`

#### Scenario: 物理对象语句

- **WHEN** 依次执行 `CREATE TABLESPACE ts LOCATION ''`、建表 `TABLESPACE ts`、
  `ALTER TABLE t SET (fillfactor=70)`、`DROP TABLESPACE ts`
- **THEN** 全部成功（空操作）

#### Scenario: TEMP 与 schema 授权

- **WHEN** 执行 `CREATE TEMP TABLE tt (id BIGINT PRIMARY KEY)` 与
  `GRANT SELECT ON ALL TABLES IN SCHEMA public TO public`
- **THEN** 语句成功
