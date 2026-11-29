# Tasks

- [x] 1.1 AST/解析：`MERGE INTO ... USING ... ON ... WHEN MATCHED THEN UPDATE SET ... WHEN [NOT] MATCHED ...`；验证：六条测试语句
- [x] 1.2 执行：目标行扫描 + 源行匹配、`21000` 重复匹配检测、更新/插入分支
- [x] 1.3 校验：更新复用 `update_child_row`（NOT NULL/CHECK/唯一/外键/RLS/索引/级联），插入复用 `insert`
- [x] 1.4 权限：`WHEN MATCHED` 需要 `UPDATE`、`WHEN NOT MATCHED` 需要 `INSERT`
- [x] 1.5 源为派生表（子查询）与别名的支持
- [x] 1.6 新增 `crates/dayudb/tests/merge.rs`（6 个用例）；验证：`cargo test -p dayudb --test merge`
- [x] 1.7 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 1.8 `openspec validate 2026-11-28-m5f-merge --strict` 通过
