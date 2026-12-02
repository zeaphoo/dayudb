# Design: 窗口帧

## 表示

```rust
enum FrameUnits { Rows, Range, Groups }
enum FrameBound { UnboundedPreceding, Preceding(i64), CurrentRow, Following(i64), UnboundedFollowing }
struct WindowFrame { units: FrameUnits, start: FrameBound, end: FrameBound }
```

`OVER (...)` 里无帧时沿用默认帧（等价 `RANGE UNBOUNDED PRECEDING AND CURRENT ROW`；
无 `ORDER BY` 时整分区），不改变既有行为。

## 求值

在已排序的分区（`ordered: Vec<(order_keys, row_index)>`）上，为每个位置算出
`[start, end]` 下标区间：

- **ROWS**：`position ± n`，钳制到 `[0, len-1]`；`start > end` 视为空帧。
- **RANGE**：
  - `UNBOUNDED PRECEDING` → 0；`UNBOUNDED FOLLOWING` → len-1；
  - `CURRENT ROW` → 当前 peer 组的首（起点）/尾（终点）；
  - `n PRECEDING/FOLLOWING` → 要求恰好一个 `ORDER BY` 键且为数值
    （BIGINT/DOUBLE/NUMERIC），按 `key - current_key` 的差值与 `n` 比较；
    `DESC` 时方向翻转。非数值键返回 `0A000`。
- **GROUPS**：`peer 组序号 ± n` → 该组首/尾位置；越界按分区边界钳制/空帧。

聚合窗口按 `arg_values[start..=end]` 切片调用 `aggregate_from_values`
（空切片：`count` = 0，`sum/min/max/avg` = NULL，与既有语义一致）。
`rank`/`dense_rank`/`row_number` 与帧无关。

## 代价

每个位置一次切片聚合：`ROWS`/`GROUPS` 的 O(n²) 最坏情况对 OLTP 规模可接受；
排序、帧计算都在内存中（沿用「无 spill」的既有边界）。

## 非法组合（解析期 `42P20`）

- 起点 `UNBOUNDED FOLLOWING`、终点 `UNBOUNDED PRECEDING`；
- `BETWEEN <n FOLLOWING | CURRENT ROW> AND <CURRENT ROW | n PRECEDING>`；
- `GROUPS`/`RANGE` 的偏移量必须是整数字面量（非整数 → `42601`）。
