# Proposal: Catalog 反查最小集（Step 1 / A3）

## Why

psql 与 ORM 反射会调用 `pg_get_viewdef`、`pg_index_has_property`、
`pg_index_column_has_property`；当前这些函数不存在，导致 `\d`/视图反射失败。

## What Changes

- `pg_get_viewdef(view)`：按名字或 oid 返回视图 SQL；
- `pg_index_has_property(index, prop)`：返回索引级属性（clusterable/index_scan/...）；
- `pg_index_column_has_property(index, col, prop)`：返回列级属性（asc/desc/nulls/...）。

## Impact

- 受影响 capability：`sql-core`。
- `current_setting`、`has_*_privilege`、`pg_indexam_has_property` 仍未实现，留待 A3.2。
