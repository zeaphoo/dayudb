# Proposal: schema 限定符

## Why

`SELECT * FROM nonexistent_schema.deep` 当前会读到 `main.deep`：解析器在 `parse_from_item`
里遇到 `.` 就把前缀丢掉（`name = self.ident()`）。迁移脚本里的 `public.users`
“能用”只是因为它恰好被当成了 `users`；一旦脚本写错 schema，数据库不会报错，而是读写另一张表。

同样的问题存在于 DML 与 DDL：`INSERT INTO public.t`、`CREATE INDEX ... ON public.t` 都只是
丢弃前缀；而 `CREATE TABLE other.t` 会解析失败或落到 `main`。这与路线图阶段 1 的
“不静默读错对象”直接冲突。

## What Changes

- 解析器新增统一的限定名解析：`main` 与 `public` 视为同一 schema，返回裸对象名；
  其他前缀一律 `3F000`；超过两段的名字 `42601`。
- 读路径额外允许 `pg_catalog` 与 `information_schema`（目录视图），保留限定名交给
  目录解析；写入/DDL 对这两个 schema 返回 `42501`（只读）。
- 覆盖所有对象名入口：`FROM`（表/函数）、`INSERT`/`UPDATE`/`DELETE`/`MERGE`/`TRUNCATE`、
  `CREATE/DROP/ALTER` 的表、视图、物化视图、序列、索引、类型、域，以及触发器/策略的所属表。
- 目录视图解析支持 `pg_catalog.` 前缀；`public.t` 与 `main.t` 命中同一对象。

## Impact

- 受影响 capability：`sql-core`（新增 2 条 requirement）、`catalog-compat`（1 条）。
- 代码：`dayudb-sql` 的 parser 与 `catalog_views`。
- 兼容性：`public.` 前缀继续可用；拼错 schema 从“静默落到 main”变为 `3F000`，属于有意的
  BREAKING；`SET search_path` 的语义边界保持为“只接受 main/public”（1.1 已实现）。
