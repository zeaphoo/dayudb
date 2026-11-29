# Design: m3b-statistics

## Decisions

### D1. 固定步长采样

`step = max(rows / 3000, 1)`，`rows.step_by(step)` 取样。相比随机采样：
确定性（同一数据 → 同一统计）、实现简单、无需随机数依赖。代价是对周期性数据可能失真，
但比全表扫描更接近生产行为。

### D2. MCV 与直方图都存编码后的 cell

统计信息只存编码字节（与索引 key 相同的 `encode_cell`），比较/解码使用列类型。
这样 `ANALYZE` 与选择率估算不需要理解具体类型即可完成「排序、取边界、等值匹配」。

- MCV：按频率降序取前 10 个，频率为「占样本比例」。
- 直方图：对 distinct 值排序后按 `max(len/16, 1)` 步长取右边界，最后补上最大值，最多 17 个边界。

### D3. 选择率公式

```
col = const:
  MCV 命中        -> 该值频率
  未命中          -> max(0, 1 - null_frac - MCV 质量) / max(distinct - |MCV|, 1)
范围谓词:
  直方图定位桶 i  -> (i + 0.5) / 桶数
  无直方图        -> (value - min) / (max - min)
```

`>`/`>=` 取 `1 - fraction`。

### D4. 编码版本 1 → 2

`STATS_TYPE` 的 payload 在原有字段后追加 MCV 段与直方图段。
`decode_stats` 按版本读取，旧统计（版本 1）读出空 MCV/直方图，规划器自动回退到旧的均匀估算。

## Risks / Trade-offs

- [采样可能漏掉极稀有值] → MCV 只表示高频值，稀有值走「剩余均分」，与 PostgreSQL 思路一致。
- [周期性数据失真] → 文档说明；需要精确统计时可对小表执行 `ANALYZE`（表小则全量取样）。
- [MCV 与直方图无自动失效] → 与现有统计一致，结构变更会删除统计、需要重新 `ANALYZE`。
