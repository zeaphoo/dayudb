# Proposal: m3-optimizer

## Why

M2 的计划器是纯规则的：有索引就用索引、按 FROM 顺序连接、`EXPLAIN` 只有节点没有估算。
真实查询里低选择性的索引扫描可能比全表扫描更慢，连接顺序也会决定中间结果大小。
M3 引入统计信息与代价模型，让计划选择基于数据而不是猜测，并让 `EXPLAIN` 能解释「为什么选这个计划」。

## What Changes

- **统计信息**：新增 `ANALYZE [table]`，采集表行数、总字节、列级 `null_frac`、distinct、min/max、
  平均宽度；统计信息持久化在 Catalog，缺失时使用默认估算。
- **代价模型**：顺序扫描、索引扫描、哈希连接、嵌套循环、聚合的估算代价；
  可配置 `seq_page_cost` / `random_page_cost` / `cpu_tuple_cost` / `cpu_operator_cost`。
- **索引选择**：从「有索引就用」改为「在顺序扫描与候选索引中取最低代价」；
  低选择性条件会明确选择 `SeqScan`。
- **连接顺序**：全内连接链按估算行数贪心重排；外连接保持用户书写顺序。
- **谓词/投影下推**：单表谓词下推到扫描节点，投影只保留被引用的列（逻辑层面）。
- **计划缓存**：会话级缓存 SQL → 解析/计划结果，DDL 与 `ANALYZE` 后失效。
- **诊断**：`EXPLAIN` 输出估算行数与代价；`EXPLAIN ANALYZE` 实际执行 SELECT，
  返回实际行数与耗时，并保留估算值用于对比。

**明确不做**：Cascades/Volcano 优化器、直方图与 MCV（M3 只做基础统计）、
自适应执行、并行计划、`EXPLAIN (FORMAT JSON)`、DML 的 `EXPLAIN ANALYZE`。

## Capabilities

### New Capabilities

- `query-optimizer`：统计采集、选择率估算、代价模型、索引与连接顺序选择、计划缓存与 `EXPLAIN ANALYZE`。

### Modified Capabilities

- `sql-core`：新增 `ANALYZE` 与 `EXPLAIN ANALYZE` 语法及错误行为。
- `secondary-indexes`：索引选择从固定优先级改为代价比较。

## Impact

- Catalog 新增统计信息记录（`!cat/st/{table}`），表元数据不变；旧数据无需迁移。
- `ANALYZE` 全表扫描并写统计信息；大表在 M3 为全量采样，采样率与增量统计留到 M5。
- `EXPLAIN ANALYZE` 只允许 `SELECT`，避免误执行 DML。
- 计划缓存以 SQL 文本为键；DDL/ANALYZE 后全量失效，避免陈旧计划。
- 新增 SQLSTATE：`0A000`（`EXPLAIN ANALYZE` 用于非 SELECT）、`58P01`（统计信息损坏）。
