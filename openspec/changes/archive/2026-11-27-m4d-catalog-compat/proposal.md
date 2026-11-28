# Proposal: m4d-catalog-compat

## Why

M4 要求 psql 与 JDBC/ORM 能读取元数据，但当前只有 `pg_tables` 一个基础视图。
psql 的 `\d`、`\dt`、`\l`、`\df`、`\dn` 等命令会查询 `pg_class`、`pg_attribute`、
`pg_index`、`pg_constraint`、`pg_database`、`pg_proc` 与 `information_schema`，
这些对象缺失会直接报错。

本 change 补齐 M4 所需的 Catalog 兼容视图与 psql 元命令依赖的 SQL 能力。

## What Changes

- 新增 `pg_catalog` 虚拟视图：`pg_class`、`pg_namespace`、`pg_am`、`pg_attribute`、
  `pg_attrdef`、`pg_type`、`pg_index`、`pg_constraint`、`pg_collation`、`pg_policy`、
  `pg_roles`、`pg_database`、`pg_proc`、`pg_statistic_ext`、`pg_publication*`、
  `pg_inherits`。
- 新增 `information_schema` 视图：`tables`、`columns`、`schemata`、`views`、
  `sequences`、`table_constraints`、`key_column_usage`、`referential_constraints`。
- 补齐 psql 元数据查询依赖的 SQL 能力：`CASE`、`~`/`!~`、`OPERATOR(...)`、
  `COLLATE`、`::` 转换、数组类型/下标、`FROM function(...)`、`UNION ALL VALUES`。
- 补齐元数据函数：`pg_get_userbyid`、`pg_table_is_visible`、`format_type`、
  `pg_get_expr`、`pg_get_indexdef`、`pg_get_constraintdef`、`pg_partition_ancestors`、
  `pg_encoding_to_char`、`array_length`、`array_to_string` 等。
- 新增 `crates/dayudb/tests/m4.rs` 覆盖 psql `\d` / `\dt` / 索引与 information_schema 查询。

**明确不做**：TLS、`COPY`、`LISTEN/NOTIFY`、SQL 游标、取消键、`pg_regress` 与外部驱动矩阵。

## Capabilities

### New Capabilities

- `catalog-compat`：PostgreSQL 兼容的 Catalog 虚拟视图与 psql 元数据查询能力。

### Modified Capabilities

- `sql-core`：新增 CASE、正则匹配、`OPERATOR()`、`COLLATE`、`::`、数组下标与
  `VALUES` 查询体等表达式/查询语法。

## Impact

- 虚拟 Catalog 从存储 Catalog 按需投影，不写入磁盘，不改变现有存储格式。
- `pg_class` 为表、视图、序列和索引生成稳定 OID；约束与索引 OID 用于 psql 关联查询。
- 仅增加只读元数据能力，不改变 DML/事务语义。
