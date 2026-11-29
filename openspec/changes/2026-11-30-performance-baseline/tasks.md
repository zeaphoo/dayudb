# Tasks

- [x] 1.1 `point_lookup_key`：主键全列等值（常量/参数/`CAST`），复合主键顺序无关
- [x] 1.2 `SELECT` 流式路径使用点查；`UPDATE`/`DELETE` 通过 `candidate_rows` 使用点查
- [x] 1.3 修复 `IndexScan` 绕过于 RLS 的问题（`scan_table_index` 应用策略）
- [x] 2.1 CLI / server `--durability sync|buffered`
- [x] 3.1 `examples/bench.rs`：point/scan/insert/mixed + p50/p99 + JSON
- [x] 3.2 `scripts/bench`：批量运行、表格输出、`--check` 基线比较
- [x] 3.3 `tests/bench/baseline.jsonl` + `tests/bench/README.md`
- [x] 4.1 `crates/dayudb/tests/point_lookup.rs`（扫描计数为 0、复合主键、DML、RLS 索引）
- [x] 4.2 更新 `docs/operations.md`、`docs/architecture.md`、`README.md`
- [x] 4.3 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` / `scripts/compat` 通过
- [x] 4.4 `openspec validate 2026-11-30-performance-baseline --strict` 通过
