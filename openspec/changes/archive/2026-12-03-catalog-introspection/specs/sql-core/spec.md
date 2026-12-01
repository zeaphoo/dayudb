# Spec Delta

## ADDED Requirements

### Requirement: Catalog 反查最小集

`pg_get_viewdef(view)` MUST 接受视图名或 oid 并返回创建视图时的 SQL。
`pg_index_has_property(index, prop)` MUST 接受索引名或 oid，返回已知属性布尔值或 NULL。
`pg_index_column_has_property(index, col, prop)` MUST 按 1-based 列序号返回
`asc`/`desc`/`nulls_first`/`nulls_last`/`orderable`/`returnable`/`search_array`/
`search_nulls`/`distance_orderable`。

#### Scenario: 视图定义

- **WHEN** 创建 `CREATE VIEW v AS SELECT id FROM t` 并执行 `pg_get_viewdef('v')`
- **THEN** 返回 `SELECT id FROM t`

#### Scenario: 索引属性

- **WHEN** 对默认升序索引执行 `pg_index_column_has_property('i',1,'asc')`
- **THEN** 返回 true；`desc` 返回 false
