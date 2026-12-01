# Proposal: Schema 对象与限定名（A1）

## Why

多 schema 是 ORM/迁移脚本的基础；此前除 `main`/`public` 外一律 `3F000`。

## What Changes

- catalog `Schema`（`!cat/sc/<name>`，name/owner）；
- `CREATE [IF NOT EXISTS] SCHEMA name [AUTHORIZATION role]`；
- `ALTER SCHEMA name OWNER TO role`；
- `DROP SCHEMA [IF EXISTS] name [CASCADE|RESTRICT]`，CASCADE 删除 schema 前缀下的表/视图/序列；
- `schema.table` 解析为规范名 `schema.table`；未知 schema 在执行期 `3F000`；同名表跨 schema 不冲突。

## Impact

- 受影响 capability：`sql-core`、`storage-engine`。
- 未限定名仍落 public，`search_path` 尚未生效；schema rename `0A000`。
