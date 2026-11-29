# Tasks

## 1. 解析

- [x] 1.1 `parser.rs`：新增 `object_name` / `from_object_name` 与 schema 校验
- [x] 1.2 替换 FROM、DML、TRUNCATE、MERGE 的对象名入口
- [x] 1.3 替换 CREATE/DROP/ALTER 的表、视图、物化视图、序列、索引、类型、域入口
- [x] 1.4 替换 CREATE/DROP TRIGGER、POLICY 的所属表入口

## 2. 目录

- [x] 2.1 `catalog_views::relation` 支持 `pg_catalog.` 前缀
- [x] 2.2 确认 `information_schema.*` 与裸名等价、目录 schema 写入返回 `42501`

## 3. 测试与文档

- [x] 3.1 `crates/dayudb/tests/schema_qualifier.rs`：等价、不回落、读写一致、三段名、目录只读
- [x] 3.2 覆盖索引/序列/视图/类型与别名
- [x] 3.3 协议测试：`3F000` 经 `ErrorResponse` 返回
- [x] 3.4 文档：`docs/sql-surface.md`、`docs/compatibility.md`（限定符与 `search_path` 边界）
- [x] 3.5 勾选路线图 1.2；`scripts/ci` 全绿；归档本 change
