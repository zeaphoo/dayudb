# Spec Delta

## ADDED Requirements

### Requirement: 部分索引

`CREATE [UNIQUE] INDEX ... WHERE <predicate>` MUST 只对谓词为真的行写索引项；
谓词为假的行 MUST NOT 出现在索引中。更新行跨越谓词边界时 MUST 增加或删除对应条目。
`UNIQUE` 部分索引 MUST 只约束谓词为真的行。
查询谓词 MUST 蕴含索引谓词（过滤条件中存在结构相同的合取项）时，规划器 MAY 使用该索引。
`pg_index.indpred` MUST 返回谓词文本，无谓词时为 `NULL`。

#### Scenario: 只索引命中行

- **WHEN** 表中有 `active = TRUE/FALSE` 的行，创建 `CREATE INDEX ... WHERE active`
- **THEN** 只有 `active = TRUE` 的行有索引项，`EXPLAIN` 在 `WHERE active AND ...` 时使用索引

#### Scenario: 局部唯一

- **WHEN** 创建 `CREATE UNIQUE INDEX ... (v) WHERE active` 并插入两行 `active = TRUE, v = 10`
- **THEN** 第二次插入返回 `23505`；`active = FALSE` 的重复值可以共存

#### Scenario: 跨边界更新

- **WHEN** 把命中行更新为 `active = FALSE`，再插入新的 `active = TRUE, v = 10`
- **THEN** 插入成功（旧条目已删除）

#### Scenario: 元数据

- **WHEN** 查询 `pg_index.indpred`
- **THEN** 返回创建时写的谓词文本
