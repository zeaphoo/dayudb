# Tasks

- [x] 1.1 AST `Insert.query`；parser 支持 `INSERT ... SELECT`
- [x] 2.1 执行：先物化源查询，再复用逐行写入路径
- [x] 2.2 `ON CONFLICT`/`RETURNING`/identity 组合保持行为一致
- [x] 3.1 `crates/dayudb/tests/insert_select.rs`
- [x] 3.2 文档：`docs/sql-surface.md`、`docs/compatibility.md`
- [x] 3.3 勾选路线图 2.2；`scripts/ci` 全绿；归档本 change
