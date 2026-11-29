# Tasks

## 1. 流式扫描

- [x] 1.1 `streamable_select`：单表、无聚合/分组/`DISTINCT`/`ORDER BY`/行锁
- [x] 1.2 `scan_table_rows`：逐行读取 + RLS + 过滤 + 投影，`LIMIT` 命中即停，`OFFSET` 逐行跳过
- [x] 1.3 `execute_select` 快路径；`outer.is_none()` 时才启用（相关子查询回退）
- [x] 1.4 `Session::scan_rows()` 诊断计数，`ExecContext` 统计扫描行数

## 2. portal 增量读取

- [x] 2.1 `Session::stream_select(sql, params, after, max_rows)` + `StreamBatch`
- [x] 2.2 `Portal` 增加 keyset 分批状态；`Execute` 每批只读 `max_rows` 行
- [x] 2.3 `CommandComplete` 返回累计行数；不支持的查询回退到物化路径

## 3. 测试与文档

- [x] 3.1 `crates/dayudb/tests/streaming.rs`：`LIMIT 1` 只读 1 行、`OFFSET`、过滤、聚合回退、keyset 分批
- [x] 3.2 协议测试：`simple_select_streams_portal_batches`、`ordered_select_still_uses_materialized_batches`
- [x] 3.3 更新 `docs/architecture.md`、`docs/compatibility.md`、`docs/operations.md`
- [x] 3.4 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` / `scripts/compat` 通过
- [x] 3.5 `openspec validate 2026-11-29-streaming-execution --strict` 通过
