# Tasks

- [x] 1.1 `catalog::rowid_key/get/put/delete` 计数器
- [x] 1.2 `allocate_rowid` + `row_key_from_rowid`
- [x] 1.3 `create_table` 允许空主键；初始化计数器；分区拒绝
- [x] 2.1 `insert` 分配 rowid、表级排他锁
- [x] 2.2 `update`/`update_child_row` 行键不变
- [x] 2.3 `truncate` 重置、`drop_table` 清理
- [x] 3.1 `crates/dayudb/tests/rowid_tables.rs`（4 例）
- [x] 3.2 文档：`sql-surface`、`compatibility`、`storage-format`
- [x] 3.3 `scripts/ci` 全绿；归档本 change
