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
