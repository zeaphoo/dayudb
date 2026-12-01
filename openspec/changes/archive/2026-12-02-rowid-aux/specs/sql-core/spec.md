# Spec Delta

## ADDED Requirements

### Requirement: 无主键表的备份、重放与冲突处理

无主键表的物理快照与 CDC 重放 MUST 保留 rowid 计数器，重放后继续插入
MUST NOT 覆盖已有行。逻辑 dump/restore MAY 重新分配 rowid，但 MUST NOT
与已恢复行冲突。`ON CONFLICT` MUST 支持基于唯一索引的 `DO NOTHING`/`DO UPDATE`。
`MERGE` MUST 支持无主键目标表（按 `ON` 条件全表匹配；多条匹配 `21000`）。
触发器与视图 MUST 能正常读写无主键表；`EXPLAIN`、`SELECT *`、`t.*`、
`RETURNING *` MUST NOT 暴露 rowid。

#### Scenario: 逻辑 dump 恢复后继续插入

- **WHEN** dump 一个含 3 行的无主键表并在空库 restore，再插入第 4 行
- **THEN** 共 4 行；重复插入唯一索引值返回 `23505`，不会覆盖已恢复行

#### Scenario: 物理快照与 CDC 重放

- **WHEN** 从快照恢复后重放无主键表的变更，再插入新行
- **THEN** 行数与内容正确，新 rowid 不与重放行冲突

#### Scenario: ON CONFLICT

- **WHEN** 无主键表有唯一索引，插入重复值并指定 `ON CONFLICT (v) DO UPDATE`
- **THEN** 更新已有行，行数不变；`DO NOTHING` 时 `affected = 0`

#### Scenario: MERGE

- **WHEN** 对无主键目标表执行 `MERGE`，源行分别匹配/不匹配
- **THEN** 匹配行更新、未匹配行插入，结果行数正确

#### Scenario: 辅助路径不泄漏 rowid

- **WHEN** 在无主键表上创建触发器与视图，并执行 `EXPLAIN SELECT *`
- **THEN** 触发器看到 `NEW` 行；视图与 `EXPLAIN` 输出不含 rowid
