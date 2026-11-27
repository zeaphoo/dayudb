# Tasks

## 1. pg_catalog 虚拟视图

- [x] 1.1 `pg_class` / `pg_namespace` / `pg_am` / `pg_type`；验证：psql `\dt`
- [x] 1.2 `pg_attribute` / `pg_attrdef` / `pg_index` / `pg_constraint`；验证：psql `\d t`
- [x] 1.3 `pg_database` / `pg_proc` / `pg_roles` / `pg_collation` / `pg_policy`；验证：psql `\l` / `\df`
- [x] 1.4 空集兼容视图：`pg_inherits` / `pg_publication*` / `pg_statistic_ext`；验证：psql `\d t` 不报错

## 2. information_schema

- [x] 2.1 `tables` / `columns` / `schemata`；验证：查询列元数据
- [x] 2.2 `views` / `sequences`；验证：视图与序列出现在元数据中
- [x] 2.3 `table_constraints` / `key_column_usage` / `referential_constraints`；验证：主键/检查约束查询

## 3. psql 依赖的 SQL 能力

- [x] 3.1 `CASE` 表达式；验证：psql `\dt` 的类型列
- [x] 3.2 `~` / `!~` / `OPERATOR(pg_catalog.~)` / `COLLATE`；验证：psql `\d t` 第一段查询
- [x] 3.3 `::` 转换、数组类型 `[]`、下标、`FROM function(...)`、`UNION ALL VALUES`；验证：psql `\d t` 后续查询
- [x] 3.4 元数据函数：`pg_get_userbyid`、`pg_table_is_visible`、`format_type`、`pg_get_expr`、`pg_get_indexdef`、`pg_get_constraintdef` 等；验证：psql 索引/约束输出

## 4. 测试与验收

- [x] 4.1 新增 `crates/dayudb/tests/m4.rs`，覆盖 psql 查询与 information_schema；验证：`cargo test -p dayudb --test m4`
- [x] 4.2 psql 手工验收：`\d t`、`\dt`、`\di`、`\dv`、`\dn`、`\l`、`\df`
- [x] 4.3 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 4.4 `openspec validate 2026-11-27-m4d-catalog-compat --strict` 通过
- [x] 4.5 更新 README / docs 中的 Catalog 与 psql 支持说明
