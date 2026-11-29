# Tasks

- [x] 1.1 `!cat/pk`、`!cat/pt` 元数据（`PartitionKey`/`PartitionChild`/`PartitionKind`）
- [x] 1.2 解析 `PARTITION BY RANGE/LIST` 与 `CREATE TABLE ... PARTITION OF ... FOR VALUES ...`
- [x] 1.3 `CREATE TABLE ... PARTITION OF` 继承父表列/约束并追加边界 CHECK
- [x] 1.4 插入路由：按分区键选子表，无匹配返回 `23514`
- [x] 1.5 读取父表合并子表；`TRUNCATE`/`DROP TABLE` 连带处理
- [x] 1.6 元数据：`relkind='p'`、`relispartition`/`relpartbound`、`pg_inherits`
- [x] 1.7 逻辑备份/还原保留分区结构（数据只从父表导出）
- [x] 2.1 `tests/m5k.rs`（8 个用例：RANGE/LIST 路由、越界、元数据、TRUNCATE/DROP、重开库、备份还原）
- [x] 2.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 2.3 更新 README / docs/compatibility.md / PLAN 进度
- [x] 2.4 `openspec validate 2026-11-28-m5k-partitions --strict` 通过
