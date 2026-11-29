# catalog-compat Specification

## Purpose
定义 dayudb 的 PostgreSQL 兼容元数据层：把内部 Catalog 投影为只读的 `pg_catalog` 与
`information_schema` 视图，使 psql 的 `\d` / `\dt` / `\di` / `\dv` / `\dn` / `\l` / `\df`
以及 JDBC / ORM 的元数据查询无需改动即可工作。

## Requirements

### Requirement: pg_catalog 核心视图

服务器 SHALL 提供只读的 `pg_catalog` 虚拟视图 `pg_class`、`pg_namespace`、`pg_am`、
`pg_attribute`、`pg_attrdef`、`pg_type`、`pg_index`、`pg_constraint`、`pg_database`、
`pg_proc`、`pg_roles`、`pg_collation`、`pg_policy`、`pg_inherits` 等；行 MUST 由当前
Catalog 中的表、视图、序列与索引实时投影。

#### Scenario: psql 列出表

- **WHEN** 客户端执行 psql `\dt`
- **THEN** 返回用户表及其 schema、类型、拥有者

#### Scenario: psql 描述表

- **WHEN** 客户端执行 psql `\d t`
- **THEN** 返回列、类型、NOT NULL、默认值、索引与约束

### Requirement: information_schema 视图

服务器 SHALL 提供 `information_schema.tables`、`columns`、`schemata`、`views`、
`sequences`、`table_constraints`、`key_column_usage` 与 `referential_constraints`；
表/列/约束信息 MUST 与 Catalog 一致。

#### Scenario: 查询列元数据

- **WHEN** 查询 `information_schema.columns` 过滤某个表
- **THEN** 返回列名、序号、是否可空、数据类型与默认值

### Requirement: psql 元数据查询所需的 SQL 能力

SQL 层 SHALL 支持 `CASE`、`~` / `!~` 正则匹配、`OPERATOR(schema.op)`、`COLLATE`、
`::` 转换、数组类型声明与下标解析、`FROM function(...)` 与 `UNION ALL VALUES`，
以执行 psql 与常见驱动生成的 Catalog 查询。

#### Scenario: psql 表名过滤

- **WHEN** psql 发送 `relname OPERATOR(pg_catalog.~) '^(t)$' COLLATE pg_catalog.default`
- **THEN** 查询正常解析并过滤出 `t`

#### Scenario: psql 类型列

- **WHEN** psql 使用 `CASE relkind WHEN 'r' THEN 'table' ... END`
- **THEN** 返回对应类型文本

### Requirement: 元数据函数

服务器 SHALL 提供 `pg_get_userbyid`、`pg_table_is_visible`、`format_type`、
`pg_get_expr`、`pg_get_indexdef`、`pg_get_constraintdef`、`pg_partition_ancestors`、
`pg_encoding_to_char`、`array_length`、`array_to_string` 等 psql/驱动常用函数；
对不存在的对象 MUST 返回 NULL 而不是报错。

#### Scenario: 索引定义

- **WHEN** psql 查询 `pg_get_indexdef` 获取主键索引
- **THEN** 返回 `CREATE UNIQUE INDEX ... (id)` 形式的定义

#### Scenario: 约束定义

- **WHEN** psql 查询 `pg_get_constraintdef` 获取主键或 CHECK 约束
- **THEN** 返回 `PRIMARY KEY (...)` 或 `CHECK (...)` 文本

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

### Requirement: 索引操作符类元数据

服务器 SHALL 提供只读 `pg_opclass` 视图，包含 `oid`、`opcname`、`opcdefault`、`opcintype` 等列；
`pg_index.indclass` MUST 按索引列数输出对应数量的操作符类 OID，使
`unnest(indclass)` 与 `unnest(indkey)` 长度一致。

#### Scenario: SQLAlchemy 读取索引

- **WHEN** SQLAlchemy 执行 `get_indexes`
- **THEN** 返回索引名、唯一性与列名（`column_names`），不把普通列误判为表达式

### Requirement: 目录视图的 schema 限定名

目录视图 MUST 同时支持裸名与 `pg_catalog.` / `information_schema.` 限定名：
`pg_class` 与 `pg_catalog.pg_class` MUST 等价，`columns` 与 `information_schema.columns`
MUST 等价。限定名 MUST NOT 改变返回的列与行。

#### Scenario: 限定与裸名等价

- **WHEN** 分别执行 `SELECT count(*) FROM pg_class` 与 `SELECT count(*) FROM pg_catalog.pg_class`
- **THEN** 两次结果相同

#### Scenario: information_schema 限定

- **WHEN** 执行 `SELECT table_name FROM information_schema.tables`
- **THEN** 返回与 `SELECT table_name FROM tables` 相同的结果

### Requirement: 自增列的目录投影

`pg_get_serial_sequence(table, column)` MUST 返回该列自有序列的限定名
（`main.<sequence>`），没有序列时返回 `NULL`。
`information_schema.columns.is_identity` MUST 对 identity 列为 `YES`、其他列为 `NO`；
`identity_generation` MUST 为 `ALWAYS`/`BY DEFAULT`/空。
`pg_attribute.attidentity` MUST 为 `a`（ALWAYS）、`d`（BY DEFAULT）或空串。

#### Scenario: pg_get_serial_sequence

- **WHEN** 对 `SERIAL` 主键列调用 `pg_get_serial_sequence('t', 'id')`
- **THEN** 返回 `main.t_id_seq`

#### Scenario: identity 元数据

- **WHEN** 查询 `information_schema.columns` 与 `pg_attribute`
- **THEN** identity 列的 `is_identity` 为 `YES`、`attidentity` 为 `a`/`d`
