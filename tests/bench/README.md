# 性能基线

`scripts/bench` 用 `crates/dayudb/examples/bench.rs` 跑四个工作负载，结果写入
`target/bench/results.jsonl`，并与 `tests/bench/baseline.jsonl` 比较。

```bash
./scripts/bench                                        # 生成结果 + 表格
./scripts/bench --check tests/bench/baseline.jsonl     # 与基线比较（CI 可选门禁）
./scripts/bench --rows 50000 --ops 20000 --threads 8   # 更大规模
./scripts/bench --durability sync                      # 每次提交 fsync
```

| 工作负载 | 说明 |
| --- | --- |
| `point` | 主键点查 `SELECT name FROM t WHERE id = $1` |
| `scan` | `SELECT id FROM t LIMIT 10`（流式 + 提前终止） |
| `insert` | 自动提交单行插入 |
| `mixed` | 4 线程，80% 点查 + 20% 主键更新 |

## 基线规则

- **基线是机器相关的**。换机器、换编译器版本、换 `--durability` 后请重新生成并提交。
- `--check` 阈值：`ops/s >= 0.70×` 基线、`p99 <= 2.00×` 基线，可用环境变量
  `BENCH_MIN_RATIO` / `BENCH_MAX_P99_RATIO` 覆盖。
- 基准**不进 `scripts/ci`**：时间受负载与文件系统影响，容易抖动。发版前手动跑一次。

## 本机基线（2026-11，Linux，buffered）

| workload | ops/s | p50 | p99 |
| --- | --- | --- | --- |
| point | ~249k | 3µs | 6µs |
| scan | ~156k | 6µs | 8µs |
| insert | ~70k | 13µs | 29µs |
| mixed | ~232k | 7µs | 80µs |

`--durability sync` 的单行插入约 3.6k ops/s（每提交一次 fsync，~220µs）。
