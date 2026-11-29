# Tasks

- [x] 1.1 `Column.generated` 与表编码版本 6 → 7（旧版本回退为空）
- [x] 1.2 解析 `GENERATED ALWAYS AS (expr) STORED`；建表时校验表达式与 DEFAULT 互斥
- [x] 1.3 `INSERT`/`UPDATE` 计算生成列；显式写入返回 `428C9`；验证：三条用例
- [x] 2.1 `CREATE MATERIALIZED VIEW [IF NOT EXISTS] name [(cols)] AS SELECT ...`
- [x] 2.2 `REFRESH MATERIALIZED VIEW`（同事务整体替换）、`DROP MATERIALIZED VIEW [IF EXISTS]`
- [x] 2.3 `load_relation` 物化视图分支与 `decode_row_columns` 抽取
- [x] 2.4 `pg_class.relkind='m'` 与 `pg_matviews` 视图
- [x] 3.1 新增 `crates/dayudb/tests/m5h.rs`（7 个用例）
- [x] 3.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 3.3 更新 README 与 docs/compatibility.md
- [x] 3.4 `openspec validate 2026-11-28-m5h-objects --strict` 通过
