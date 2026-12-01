# Spec Delta

## ADDED Requirements

### Requirement: 无主键分区表与父表 DML

`CREATE TABLE ... PARTITION BY RANGE/LIST` MUST 允许省略 `PRIMARY KEY`。
父表 MUST NOT 存储行；`INSERT` MUST 按分区键路由到子表，并由子表分配 rowid。
父表 `SELECT` MUST 合并所有子表行并携带真实行键（供 `FOR UPDATE` 使用）。
父表 `UPDATE`/`DELETE` MUST 遍历每个子表执行并汇总 `affected` 与 `RETURNING`。
父表 `COPY TO/FROM` 与 `TRUNCATE` MUST 覆盖全部子表。
父表上的 `CREATE INDEX`、`MERGE`、`ON CONFLICT` MUST 返回 `0A000`，
要求用户在具体子表上操作。

#### Scenario: 无主键范围分区

- **WHEN** 创建无主键父表并按 `RANGE (v)` 建两个子分区，向父表插入 3 行
- **THEN** 父表可读到 3 行，子表各含自己的行，`SELECT *` 不暴露 rowid

#### Scenario: 父表 UPDATE/DELETE

- **WHEN** 对无主键父表执行 `UPDATE ... WHERE` 与 `DELETE ... WHERE`
- **THEN** 命中行分布在哪个子表就被更新/删除，`affected` 正确

#### Scenario: 父表锁行

- **WHEN** 事务 A 对父表执行 `SELECT ... FOR UPDATE`，事务 B 执行 `NOWAIT`
- **THEN** 事务 B 返回 `55P03`，说明锁落在子表行键上

#### Scenario: 父表 COPY

- **WHEN** 对无主键父表执行 `COPY TO` 后 `TRUNCATE`，再 `COPY FROM`
- **THEN** 导出/导入覆盖全部子表，行数与分区分布不变

#### Scenario: 显式拒绝

- **WHEN** 在分区父表上执行 `CREATE INDEX`、`MERGE` 或 `ON CONFLICT`
- **THEN** 返回 `0A000`，不产生静默无操作
