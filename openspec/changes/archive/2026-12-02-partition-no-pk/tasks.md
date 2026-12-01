# Tasks

- [x] 1.1 `create_table` 允许无主键 `PARTITION BY`；父表不建计数器
- [x] 1.2 `create_partition` 为无主键子表初始化 rowid 计数器
- [x] 1.3 父表 `INSERT` 在分配 rowid/冲突检查之前路由
- [x] 2.1 父表 `SELECT` 携带子表行键；`FOR UPDATE NOWAIT` 命中真实行
- [x] 2.2 父表 `UPDATE`/`DELETE` 逐子表执行并汇总结果
- [x] 2.3 父表 `COPY TO/FROM`、`TRUNCATE`、`DROP ... CASCADE` 覆盖子表
- [x] 2.4 父表 `CREATE INDEX`/`MERGE`/`ON CONFLICT` 明确 `0A000`
- [x] 3.1 `tests/partition_no_pk.rs` 8 例（路由/父表 DML/锁/COPY/dump/重开）
- [x] 3.2 文档：`sql-surface`、`compatibility`、`storage-format`
- [x] 3.3 `scripts/ci` 全绿；`test_setup` 复测；归档本 change
