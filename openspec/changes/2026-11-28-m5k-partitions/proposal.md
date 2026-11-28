# Proposal: m5k-partitions

## Why

M5 还差分区表。业务里按时间/租户/区域切分的大表是常态：没有分区只能手工建多张表再在应用层路由，
或者把数据堆在一张表里导致 `DELETE`/归档成本爆炸。PLAN 的 M5 明确要求分区表。

## What Changes

- `CREATE TABLE parent (...) PARTITION BY RANGE (col)` / `PARTITION BY LIST (col)`。
- `CREATE TABLE child PARTITION OF parent FOR VALUES FROM (x) TO (y)`（RANGE，下界含上界不含）
  与 `FOR VALUES IN (v1, v2)`（LIST）。
- 插入路由：写入父表时按分区键选择子表；没有匹配分区返回 `23514`。
- 子表自带边界 `CHECK`（如 `col >= (0) AND col < (100)`），直接写子表也会被拦下。
- 读取：查询父表返回所有子表行的并集；查询子表只返回自己的行。
- `TRUNCATE parent` 连带清空子分区；`DROP TABLE parent` 默认拒绝（`2BP01`），`CASCADE` 连带删除。
- 元数据：`pg_class.relkind='p'`（父表）、`relispartition`/`relpartbound`（子表）、`pg_inherits` 真实行。
- 逻辑备份：父表导出 `PARTITION BY`，子表导出 `PARTITION OF ... FOR VALUES ...`，
  数据只从父表导出（避免重复）。
- 新增 `crates/dayudb/tests/m5k.rs`。

**明确不做**：分区裁剪（谓词下推跳过无关分区）、`ATTACH/DETACH PARTITION`、`DEFAULT` 分区、
HASH 分区、多级子分区、分区级索引自动创建、分区键上的全局唯一约束。

## Capabilities

### New Capabilities

- `partitions`：RANGE/LIST 分区的定义、路由、读写语义与元数据。

## Impact

- 元数据：新增 `!cat/pk/{parent}`（分区键）与 `!cat/pt/{child}`（子分区边界）。
- 执行：`INSERT` 增加路由分支；`load_relation` 父表合并子表；`TRUNCATE`/`DROP TABLE` 处理分区。
- 兼容性：父表 `relkind='p'`，子表 `relispartition=true`，psql `\d+` 可读。
- 风险：父表上的查询目前扫描全部子分区（无裁剪）；父表约束（主键/唯一）在各子表内独立成立。
