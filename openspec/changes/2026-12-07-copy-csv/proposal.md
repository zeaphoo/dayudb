# Proposal: `COPY` CSV 格式

## Why

`COPY` 目前只支持文本格式（`\t` 分隔、`\N` 表示 NULL、反斜杠转义）。CSV 是导入导出
（Excel/BI/`\copy`）的事实标准，也是现有 pg 客户端最常见的用法之一。

## What Changes

- 支持 `WITH (FORMAT csv, HEADER, DELIMITER ',', NULL '', QUOTE '"')` 与旧式
  `COPY ... CSV HEADER`；文件形式（`COPY ... FROM/TO '<file>'`）与协议形式
  （`FROM STDIN` / `TO STDOUT`）共用同一套编解码。
- CSV 规则：引号内允许分隔符/换行/双写引号；未加引号的空字段是 NULL（可用 `NULL` 选项改）；
  输出按需最小加引号。
- `COPY` 选项集中到 `crates/dayudb-sql/src/copy.rs`，协议层不再自己字符串扫描选项；
  `COPY` 语句由 SQL 解析器统一解析（`dayudb_sql::parse_copy`）。
- 明确不做（`0A000`）：`FORMAT binary`、`ESCAPE` 与 `QUOTE` 不同、`FORCE_QUOTE`/
  `FORCE_NOT_NULL`/`ENCODING`/`ON_ERROR` 等选项。

## Impact

- `crates/dayudb-sql`（ast/parser/exec/copy 新模块）、`crates/dayudb-server`（CopyIn/Out）、
  `docs/sql-surface.md`、`docs/compatibility.md`。
