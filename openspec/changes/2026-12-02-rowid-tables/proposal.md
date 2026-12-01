# Proposal: 无主键表（隐藏 rowid）

## Why

dayudb 当前强制 `PRIMARY KEY`：`CREATE TABLE t (v TEXT)` 返回
`0A000: tables without PRIMARY KEY are not supported`。这挡住了：

- PostgreSQL 上游回归的 `test_setup`（第一张表就没有主键），后续 200+ 个文件级联失败；
- 大量真实 schema（日志表、队列表、中间表、`CREATE TABLE AS` 风格表）；
- ORM 自动生成的 join 表/临时表。

这不是“缺一个语法”，而是**行标识方式**的设计问题：现在行键直接由主键编码而来。

## What Changes

- 无主键表使用 **隐藏 rowid**（单调递增 `i64`，不暴露给 `SELECT *`）作为行键；
- 行键布局：`row_prefix(table) + encode_key([rowid])`，与现有主键编码同构，
  索引/变更日志/物理快照沿用同一套 key；
- rowid 分配器：catalog 元数据 `!cat/rid/<table>`，在写事务内读-改-写，
  写路径持有表级排他锁（避免并发 40001）；
- 主键从“行键来源”降级为“唯一索引”：有主键的表行为不变；
- 分区表暂不允许无主键（`0A000`），后续单独支持；
- 不暴露 `ctid`（PG 的物理 ctid 语义不同）；后续可作为只读函数补充。

## Impact

- 受影响 capability：`sql-core`、`storage-engine`、`catalog-compat`（实施时写 spec delta）。
- 代码面：`create_table`、`insert`、`update`、`delete`、`merge`、`truncate`、
  `drop_table`、`alter_column_type`、索引维护、`copy_file`、`point_lookup_key`/`candidate_rows`、
  `row_key`/`extract_pk`、CDC/备份。
- 兼容性：删除 `0A000` 限制；旧表（都有主键）完全不受影响，无需元数据版本升级。
- 风险：行键路径改动面大，需要并发/崩溃/备份回归；估时 1–2 周。
