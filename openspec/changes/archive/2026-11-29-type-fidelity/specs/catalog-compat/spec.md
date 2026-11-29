# Spec Delta

## ADDED Requirements

### Requirement: 声明类型在目录视图中的呈现

`pg_attribute` 的 `atttypid`、`atttypmod`、`attlen`、`attbyval` MUST 反映列的声明类型；
`format_type(oid, typmod)` MUST 渲染 PostgreSQL 风格的类型名（含长度/精度/时间精度）；
`information_schema.columns` MUST 返回对应的 `data_type`、`character_maximum_length`、
`numeric_precision`、`numeric_scale` 与 `udt_name`。存储类型 MUST NOT 影响这些输出。

#### Scenario: psql 描述表

- **WHEN** 对 `CREATE TABLE t (a INTEGER, b VARCHAR(20), c NUMERIC(10,2))` 执行 psql `\d t`
- **THEN** 类型列显示 `integer`、`character varying(20)`、`numeric(10,2)`

#### Scenario: pg_attribute

- **WHEN** 查询 `pg_attribute` 中 `VARCHAR(20)` 列的 `atttypid` 与 `atttypmod`
- **THEN** 返回 `1043` 与 `24`

#### Scenario: information_schema

- **WHEN** 查询 `information_schema.columns` 中 `CHAR(5)` 列
- **THEN** `data_type` 为 `character`、`character_maximum_length` 为 `5`、`udt_name` 为 `bpchar`

#### Scenario: 旧数据回退

- **WHEN** 读取 version 9 之前写入的表元数据（无声明类型）
- **THEN** `pg_attribute` 按规范类型的默认名与 typmod 回报，不报错
