# Proposal: streaming-execution

## Why

执行器把所有中间结果物化成 `Relation { columns, rows, keys }`：

- `SELECT * FROM big LIMIT 1` 也要把整表读进内存；
- 扩展查询的 `max_rows` 只是在已物化的 `QueryResult` 上切片，第一批就把全部结果算完；
- 结果集大小直接决定常驻内存，这是当前最大的性能/稳定性瓶颈。

`docs/compatibility.md` 把「portal 不是真流式」列为 L2 缺口。R4 要给出可验证的第一步。

## What Changes

- **单表流式扫描**：`SELECT` 在「单表 + 无聚合/分组/DISTINCT/ORDER BY/行锁 + 非相关子查询」时
  逐行读取存储，边读边过滤/投影；`LIMIT` 命中后立刻停止读取，`OFFSET` 逐行跳过。
- **portal 增量读取**：简单查询的 `Execute max_rows=N` 用 keyset 分页（上一批最后一行键）
  逐批读取，每批内存与 `N` 相关，而不是与结果集大小相关。
- `Session::scan_rows()`：诊断计数（最近语句从存储读取的行数），供测试与后续
  `EXPLAIN ANALYZE` 使用。
- `Session::stream_select()`：对外暴露分批读取，供 portal 使用；不支持的查询返回 `None`。

**明确不做**（本轮）：

- 不把整个执行器改成迭代器/火山模型；连接、聚合、排序、集合运算、子查询仍物化。
- 不做 spill / `work_mem` 配额 / 并行 / 向量化。
- 带 `ORDER BY`、聚合、`DISTINCT`、`LIMIT`、`OFFSET` 的查询仍走物化路径（先保证语义正确）。
- 相关子查询（`outer` 非空）不走流式，避免丢失外层列上下文。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `relational-queries`：单表流式扫描与 `LIMIT` 提前终止。
- `pgwire-protocol`：portal 分批按需读取，而不是整结果集物化后再切片。

## Impact

- `dayudb-sql::exec`：新增 `scan_table_rows` / `stream_select` / `project_row`，
  `execute_select` 增加时流式快路径；`ExecContext` 增加 `scanned_rows`。
- `dayudb-sql::Session`：`scan_rows()`、`stream_select()`、`StreamBatch`。
- `dayudb-server`：`Portal` 增加 `StreamState`；`execute_portal` 优先走 keyset 分批。
- 测试：`crates/dayudb/tests/streaming.rs`、协议层 `simple_select_streams_portal_batches`。
- 风险：快路径与相关子查询、RLS、`FOR UPDATE` 的边界；已通过 `outer.is_none()` 与
  `streamable_select` 的条件收窄，并为不支持的形状保留物化回退。
