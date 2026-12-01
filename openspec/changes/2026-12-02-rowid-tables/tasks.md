# Tasks（提案阶段；实施时逐项建独立 change 或作为本 change 的任务）

## 0. 设计确认

- [ ] 0.1 确认隐藏 rowid（而非 ctid/UUID）与每表计数器方案
- [ ] 0.2 确认表级排他锁串行化无主键表写入（接受并发度下降）
- [ ] 0.3 确认分区表/`MERGE` 无唯一约束/`ctid` 的限制与错误码

## 1. 行键与分配器

- [ ] 1.1 `catalog::rowid_key(table)`、计数器读写（8 字节大端）
- [ ] 1.2 `allocate_rowid(tx, table)`；插入路径加表级排他锁
- [ ] 1.3 `row_key` 支持空主键；`extract_pk` → `extract_row_suffix` 并审计调用点

## 2. DDL/DML

- [ ] 2.1 `create_table` 允许空主键；初始化计数器；分区表拒绝
- [ ] 2.2 `insert`：rowid 分配、跳过 pkey 冲突、索引后缀用 rowid
- [ ] 2.3 `update`/`delete`：行键不变；索引维护
- [ ] 2.4 `truncate` 重置计数器；`drop_table` 删除计数器
- [ ] 2.5 `on conflict`/`merge` 的唯一匹配路径
- [ ] 2.6 `alter_column_type`、索引重建对 rowid 表生效

## 3. 辅助路径

- [ ] 3.1 `copy_file`、触发器、RLS、视图
- [ ] 3.2 `point_lookup_key`/`candidate_rows` 显式处理空主键
- [ ] 3.3 `t.*`/`RETURNING *`/`EXPLAIN` 不泄漏 rowid

## 4. 备份与恢复

- [ ] 4.1 逻辑 dump/restore：无主键表重新分配 rowid
- [ ] 4.2 物理快照：计数器 key 包含在快照/恢复中
- [ ] 4.3 CDC replay：rowid key 同库可重放

## 5. 测试与收尾

- [ ] 5.1 `crates/dayudb/tests/rowid_tables.rs`（DDL/DML/索引/约束/辅助）
- [ ] 5.2 并发插入/崩溃恢复测试
- [ ] 5.3 上游 `test_setup` 复测
- [ ] 5.4 文档：`sql-surface`、`compatibility`、`storage-format`
- [ ] 5.5 spec delta（sql-core/storage-engine/catalog-compat）与归档
