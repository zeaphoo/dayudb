# Tasks

- [x] 1.1 `ColumnStats` 增加 `mcv` / `histogram`，统计编码版本 1 → 2（旧版本可读）
- [x] 1.2 `ANALYZE` 改为固定步长采样（上限 3000 行），计算 MCV（前 10）与等深直方图（≤17 边界）
- [x] 1.3 选择率：`=` 用 MCV 频率 + 剩余均分；范围谓词用直方图桶定位，回退线性插值
- [x] 2.1 新增 `crates/dayudb/tests/m3b.rs`（倾斜分布、范围估算、重开库）
- [x] 2.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 2.3 更新 README 与 PLAN 的 M3 进度
- [x] 2.4 `openspec validate 2026-11-28-m3b-statistics --strict` 通过
