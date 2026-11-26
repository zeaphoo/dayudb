# Design: m3-optimizer

## Context

见 `proposal.md`。M2 的执行器是物化关系模型，计划选择散落在 `exec.rs`：
索引选择只判断「前导列有等值」，连接固定 FROM 顺序，`EXPLAIN` 由 AST 直接打印。
M3 要把「统计 → 选择率 → 代价 → 计划」抽成独立模块，同时保持 M2 的语义不变。

## Goals / Non-Goals

**Goals:**

- `ANALYZE` 后，`EXPLAIN` 能看到估算行数与代价，并能对比 `EXPLAIN ANALYZE` 的实际值。
- 低选择性条件不再盲目走索引。
- 三表以上全内连接能按估算行数调整顺序，且结果与 M2 完全一致。
- 计划缓存可观测（命中/失效），DDL 后不会复用陈旧计划。

**Non-Goals:**

- 不做直方图/MCV/多列相关性；`distinct` 为精确值，范围选择率用 min/max 线性插值。
- 不做 Cascades、连接代价的物理属性（排序、分布）。
- 不做 DML 的 `EXPLAIN ANALYZE`。
- 不做统计信息自动更新（auto-analyze）。

## Decisions

### D1. 统计信息格式

表级：`row_count`、`total_bytes`、`analyzed_at`。
列级：`null_frac`、`distinct`（精确去重数）、`min`/`max`（编码后的 cell 字节）、`avg_width`。

- 存储：`/ns/{ns}/db/{db}/!cat/st/{table}`，revisioned `STATS_TYPE=6, version=1`。
- `ANALYZE` 无参数时分析当前库所有表；有参数时只分析指定表。
- 缺失统计时使用默认值：`row_count=1000`、`distinct=100`、`null_frac=0`、范围选择率 `0.33`。
- 大表全量扫描在 M3 可接受；M5 引入采样率与 `pg_statistic` 风格分块。

### D2. 选择率

- 等值：`1 / max(distinct, 1)`；`IN` 列表按 `n/distinct` 截断到 1；NULL 比较返回 0。
- 范围：有 min/max 且类型可比较时按区间比例；否则 `0.33`。
- `AND`：相乘；`OR`：`1 - (1-s1)(1-s2)`；`NOT`：`1-s`。
- 连接等值：`1 / max(distinct_left, distinct_right)`，再与两侧选择率相乘。
- 估算行数下限为 1，上限为输入行数乘积。

### D3. 代价常量与公式

可配置常量（默认值）：

| 参数 | 默认 |
| --- | --- |
| `seq_page_cost` | 1.0 |
| `random_page_cost` | 4.0 |
| `cpu_tuple_cost` | 0.01 |
| `cpu_index_tuple_cost` | 0.005 |
| `cpu_operator_cost` | 0.0025 |

- `SeqScan = pages * seq_page_cost + rows * cpu_tuple_cost`
- `IndexScan = log2(rows) * random_page_cost + matched_rows * (cpu_index_tuple_cost + random_page_cost)`
- `HashJoin = build_rows + probe_rows + output_rows * cpu_tuple_cost`
- `NestedLoop = left_rows * right_rows * cpu_operator_cost`
- `HashAggregate = input_rows * cpu_operator_cost + groups * cpu_tuple_cost`

### D4. 索引选择

对每个可用索引计算 `IndexScan` 代价，与 `SeqScan` 比较取最小；没有统计时沿用 M2 规则
（前导列等值优先），避免 `ANALYZE` 前行为突变。`EXPLAIN` 输出选择原因（`cost=`）。

### D5. 连接顺序

- 把全内连接链（`INNER`/`CROSS`，无外连接）展开为表列表与条件列表。
- 以估算行数升序贪心：每次选择与当前结果连接后估算输出最小的表。
- 外连接保持书写顺序；含派生表/子查询时按估算行数参与排序。
- 条件在所有相关表就位后立即应用（INNER 语义允许）。
- 结果正确性由「重排前后结果集合一致」测试保证。

### D6. 下推

- 单表 `WHERE` 条件下推到扫描节点（执行时先过滤再投影，减少中间行）。
- 投影裁剪：只读取/保留被 SELECT、WHERE、ORDER BY、JOIN 引用的列；`SELECT *` 不裁剪。
- M3 不做跨 join 的谓词下推与等价类推导。

### D7. 计划缓存

- 会话级 `HashMap<String, CachedStatement>`，上限 64，超出按插入顺序淘汰。
- 缓存对象是解析后的 `Statement` 与计划元数据（索引名、连接顺序）。
- DDL 与 `ANALYZE` 成功后清空缓存；语法错误不缓存。
- 通过 `EXPLAIN` 的 `plan_cache` 统计暴露命中/失效（内部指标，CLI 可选打印）。

### D8. EXPLAIN 与 EXPLAIN ANALYZE

- `EXPLAIN` 遍历计划树，节点后附 `(rows=估算, cost=代价)`。
- `EXPLAIN ANALYZE` 仅允许 `SELECT`：先执行查询，记录总耗时与实际行数；
  输出保留估算树，并在末尾追加 `Execution: actual rows=N time=T ms`。
- M3 不做逐节点计时；逐节点 instrumentation 留到 M5。

### D9. 兼容性

统计信息是可选元数据；缺失时默认估算，不改变 M2 结果。Catalog 表/索引/视图/序列格式不变。

## Risks / Trade-offs

- [统计缺失导致计划与 ANALYZE 后不同] → 明确默认值，`EXPLAIN` 标注 `no stats`。
- [全量 ANALYZE 大表慢] → M3 接受；M5 采样。
- [贪心连接顺序非最优] → 只做贪心，文档标注非最优；M4 评估 DP。
- [计划缓存陈旧] → DDL/ANALYZE 全量失效；缓存键含 SQL 文本。
- [范围选择率线性插值对非均匀数据不准] → 标注为近似，M5 直方图改进。

## Migration Plan

无格式迁移：新增统计 key，删除后自动回退默认估算。M2 数据可直接运行 M3。

## Open Questions

- 是否在 M3 暴露 `SET seq_page_cost = ...`（会话参数）还是只读配置。
- 计划缓存是否需要按参数类型区分（当前按 SQL 文本）。
