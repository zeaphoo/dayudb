# Proposal: m3b-statistics

## Why

M3 的统计信息只有 `null_frac`、`distinct`、`min`/`max`，且 `ANALYZE` 是全表精确统计。
两个问题：

- 数据倾斜（如 95% 行都是同一个值）时，`distinct` 推出的均匀分布估算会差一个数量级，
  选错索引/连接方式；
- 大表上 `ANALYZE` 全表扫描代价高，与 PostgreSQL 的采样行为不一致。

PLAN 的 M3 明确要求「ANALYZE 采样、MCV、等深直方图」。

## What Changes

- 统计粒度：`ANALYZE` 从全表改为**固定步长采样**（超过 3000 行时按 `len/3000` 取样），
  保证同一份数据得到同一份统计。
- 列统计新增：MCV（最常见值 + 频率，最多 10 个）与等深直方图（最多 17 个边界）。
  统计编码版本 1 → 2，旧统计可读。
- 选择率估算：
  - `col = const` 命中 MCV 时直接用其频率；否则把剩余概率平均分配给非 MCV 的 distinct 值；
  - 范围谓词优先用直方图定位桶，再回退到 min/max 线性插值。
- 新增 `crates/dayudb/tests/m3b.rs`：倾斜分布、范围估算、统计持久化。

**明确不做**：多列（扩展）统计、`ANALYZE` 的 `n_distinct` 负数语义、直方图与 MCV 的自动失效策略、
连接顺序重排与 `MergeJoin`/位图扫描（另立 change）。

## Capabilities

### New Capabilities

- `statistics`：采样统计、MCV、等深直方图与选择率估算的行为契约。

## Impact

- 磁盘格式：统计信息编码版本 1 → 2（只追加，旧版本按空 MCV/直方图解读）。
- 规划：等值与范围谓词的行数估算更贴近真实分布，索引选择随之改变。
- 性能：`ANALYZE` 在大表上从 O(n) 全量统计降为固定上限的采样。
