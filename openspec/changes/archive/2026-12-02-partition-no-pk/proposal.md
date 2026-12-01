# Proposal: 无主键分区表

## Why

`CREATE TABLE ... PARTITION BY ...` 此前强制要求 `PRIMARY KEY`，与无主键表的能力不一致；
PG 的 `test_setup` 等语料也会创建无主键分区表。若允许但父表 DML 只扫父表（没有行），
会出现静默 0 行，违反“不支持必须报错”的原则。

## What Changes

- 允许 `PARTITION BY RANGE/LIST` 不声明主键；每个无主键子表维护自己的 rowid 计数器。
- 父表 `INSERT` 路由到子表，且不再消耗父表 rowid。
- 父表 `SELECT ... FOR UPDATE` 携带子表行键，锁真实的子表行。
- 父表 `UPDATE`/`DELETE` 按子表逐个执行并汇总 `affected`/`RETURNING`。
- 父表 `COPY TO/FROM`、`TRUNCATE` 覆盖全部子表；`DROP ... CASCADE` 清理子表计数器。
- 明确拒绝父表上的 `CREATE INDEX`、`MERGE`、`ON CONFLICT`（`0A000`），要求到子表操作。
- 逻辑 dump/restore 与崩溃/重开路径保持 rowid 计数一致。

## Impact

- 受影响 capability：`sql-core`、`storage-engine`。
- 移除无主键分区表的 `0A000` 限制；父表分区 DML 从静默无操作变为真实执行。
- 无元数据版本变更：父表没有行前缀，子表 `primary_key` 为空即表示使用 rowid。
