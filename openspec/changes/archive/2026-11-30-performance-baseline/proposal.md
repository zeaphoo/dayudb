# Proposal: performance-baseline

## Why

在此之前没有可重复的性能数字：改动执行器/存储后无法判断是变快还是变慢，
也无法回答「点查为什么这么慢」。

排查时发现一个明显问题：`SELECT ... WHERE id = ?`（主键等值）也走整表扫描——
主键就是行键，却从没用过 `get`。`UPDATE`/`DELETE` 同样整表扫描。

同时，`docs/compatibility.md` 的已知差异里没有量化依据；PLAN 里「TPC-C 达到 PG 50%」
这类验收也没有可执行的门槛。

## What Changes

- **主键点查**：过滤条件覆盖全部主键列（`AND` 连接的等值，右侧为常量/参数）时，
  `SELECT`/`UPDATE`/`DELETE` 改为一次 `get(row_key)`；复合主键与顺序无关。
- **索引路径补 RLS**：修复选择 `IndexScan` 时绕过分区策略（RLS）的问题。
- **`--durability sync|buffered`**：CLI 与 server 都可选持久化强度，用于压测与可重建数据。
- **基准工具**：`crates/dayudb/examples/bench.rs` + `scripts/bench`
  （point/scan/insert/mixed、p50/p99、JSON 输出、`--check` 与基线比较）。
- 提交本机基线 `tests/bench/baseline.jsonl` 与阈值说明。

**明确不做**：向量化、并行、列存、`work_mem`/spill、TPC-C 与 PG 同机对比
（没有稳定可比的 PG 环境，本轮以**可复现的本机基线**为准）。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `query-optimizer`：主键等值点查的访问路径与语义要求（含 RLS/权限）。

## Impact

- `dayudb-sql::exec`：`point_lookup_key`、`candidate_rows`；`scan_table_rows` 与
  `update`/`delete` 使用点查；`scan_table_index` 应用 RLS。
- CLI / server：`--durability`。
- 工具：`scripts/bench`、`tests/bench/`。
- 测试：`crates/dayudb/tests/point_lookup.rs`（点查计数、复合主键、DML、RLS 索引回归）。
