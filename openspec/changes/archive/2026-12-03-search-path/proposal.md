# Proposal: search_path 解析（A1 续）

## Why

Schema 对象已支持，但未限定名仍固定 public；ORM/迁移依赖 `SET search_path`。

## What Changes

- `SET search_path` 接受已存在 schema 列表（未知 schema 仍 `3F000`）；
- 线程级 search_path 快照，每条语句从 Session 同步；
- 读：未限定名依次查找 search_path 中的 `schema.name`，找不到回退 bare 名；
- 写：未限定 `CREATE TABLE/VIEW/SEQUENCE/CTAS` 落到第一个 schema；
- `current_schema` 返回 search_path 首项。

## Impact

- 受影响 capability：`sql-core`。
- schema rename 仍未实现。
