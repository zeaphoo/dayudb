# Spec Delta

## ADDED Requirements

### Requirement: 索引操作符类元数据

服务器 SHALL 提供只读 `pg_opclass` 视图，包含 `oid`、`opcname`、`opcdefault`、`opcintype` 等列；
`pg_index.indclass` MUST 按索引列数输出对应数量的操作符类 OID，使
`unnest(indclass)` 与 `unnest(indkey)` 长度一致。

#### Scenario: SQLAlchemy 读取索引

- **WHEN** SQLAlchemy 执行 `get_indexes`
- **THEN** 返回索引名、唯一性与列名（`column_names`），不把普通列误判为表达式
