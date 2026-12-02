# Proposal: `CREATE TEMP TABLE` 会话隔离

## Why

`CREATE TEMP TABLE` 目前按普通表处理：两个会话建同名临时表会撞名，能读到对方的数据，
会话结束也不清理。这是文档化的偏离，但属于"静默错误结果"。

## What Changes

- TEMP 表建在会话私有 schema `pg_temp_<pid>`；会话的 search_path 里它永远排第一
  （`CREATE TABLE` 这类持久 DDL 仍落 `public`，临时 schema 不是创建目标）。
- 其他会话：未限定名不可见（`42P01`）；显式限定到别人的 `pg_temp_*` 同样按不存在处理。
- 会话结束（`Session::close()` / `Drop`）删除临时 schema、表、索引与行数据。
- 目录元数据像 PG 一样可见（`pg_namespace`/`pg_tables` 列出所有 `pg_temp_*`），
  但数据访问按会话隔离。

## Impact

- `crates/dayudb-sql`（ast/parser/exec/Session）、`docs/sql-surface.md`、
  `docs/compatibility.md`、`docs/operations.md`。
- 无存储格式变化；临时 schema 与普通 schema 同构。
