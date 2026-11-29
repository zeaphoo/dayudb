# secondary-indexes Specification

## Purpose
定义二级索引的对外行为：如何创建与删除、写入时如何维护、唯一性如何判定、查询计划何时使用索引，
以及索引与表数据在事务和重启后的—致性。

## Requirements

### Requirement: 索引 DDL

`CREATE [UNIQUE] INDEX [IF NOT EXISTS] name ON table (column [ASC|DESC], ...)` SHALL 创建索引；
`DROP INDEX [IF EXISTS] name` SHALL 删除索引；重复名称 MUST 返回 `42P07`，不存在的表/列 MUST 返回
`42P01`/`42703`，索引名在库内 MUST 唯一。

#### Scenario: 创建复合索引

- **WHEN** 执行 `CREATE INDEX idx ON t (a ASC, b DESC)`
- **THEN** 索引创建成功，后续查询可使用该索引

#### Scenario: 重复索引名

- **WHEN** 已存在索引 `idx` 时再次创建同名索引
- **THEN** 返回 SQLSTATE `42P07`，已有索引不变

#### Scenario: 删除索引

- **WHEN** 执行 `DROP INDEX idx`
- **THEN** 索引元数据与全部索引条目被删除，查询不再使用它

### Requirement: 索引维护原子性

`INSERT`、`UPDATE`、`DELETE` MUST 在同一事务内维护所有相关索引；事务回滚 MUST NOT 留下索引条目；
修改索引列或主键 MUST 删除旧条目并写入新条目；`DROP TABLE` MUST 同时删除该表的所有索引。

#### Scenario: 回滚不残留索引

- **WHEN** 事务插入一行后回滚
- **THEN** 索引中不存在该行的条目，按索引列查询不到它

#### Scenario: 更新索引列

- **WHEN** 更新某行的索引列
- **THEN** 旧索引值查不到该行，新索引值可以查到

#### Scenario: 删除表清理索引

- **WHEN** 对有索引的表执行 `DROP TABLE`
- **THEN** 索引定义与条目全部删除，重新建同名索引不冲突

### Requirement: 唯一索引与 NULL

`UNIQUE INDEX` MUST 拒绝索引列组合重复的行并返回 `23505`；索引列中任一分量为 NULL 时
MUST 视为互不相等；复合唯一索引 MUST 按整组值判重。

#### Scenario: 唯一索引冲突

- **WHEN** 已存在 `(1, 'a')`，向唯一索引 `(a, b)` 插入 `(1, 'a')`
- **THEN** 返回 SQLSTATE `23505`，不写入该行

#### Scenario: NULL 不冲突

- **WHEN** 唯一索引列为 `(a)`，先后插入两行 `a = NULL`
- **THEN** 两次都成功

#### Scenario: 回滚后唯一性释放

- **WHEN** 事务插入唯一值后回滚，另一事务再插入相同值
- **THEN** 第二次插入成功

### Requirement: 索引选择与结果等价

当 `WHERE` 对索引前导列存在等值或范围条件，或 `ORDER BY` 顺序与索引顺序一致时，
计划 SHALL 优先选择 `IndexScan`；无论选择索引还是全表扫描，查询结果 MUST 完全一致；
`EXPLAIN` MUST 暴露实际选择的访问路径与索引名。

#### Scenario: 等值条件使用索引

- **WHEN** 表在 `id` 上有索引，执行 `EXPLAIN SELECT * FROM t WHERE id = 1`
- **THEN** 计划包含 `IndexScan` 与索引名

#### Scenario: 无前导列条件退化为全表扫描

- **WHEN** 索引为 `(a, b)`，查询只对 `b` 过滤
- **THEN** 计划使用 `SeqScan`，结果仍然正确

#### Scenario: 索引与全表扫描结果一致

- **WHEN** 同一查询分别在强制索引与强制全表扫描下执行
- **THEN** 两者返回的行集合与顺序（有 `ORDER BY` 时）完全一致

### Requirement: 索引构建与持久化

`CREATE INDEX` SHALL 在同一事务内扫描现有行并建立索引；构建期间 MUST 对目标表加锁，
使并发写入等待或失败；索引定义与条目 MUST 持久化，重启后无需重建即可使用。

#### Scenario: 为已有数据建索引

- **WHEN** 表已有 100 行后执行 `CREATE INDEX`
- **THEN** 100 行都有对应索引条目，按索引列查询能找到全部匹配行

#### Scenario: 重启后索引可用

- **WHEN** 创建索引并提交后重启进程
- **THEN** 索引定义仍存在，`EXPLAIN` 仍可选择该索引

#### Scenario: 构建期间并发写入

- **WHEN** `CREATE INDEX` 正在执行时另一会话插入行
- **THEN** 插入等待索引构建完成或返回锁错误，不产生缺失索引条目的行

### Requirement: 连接内表的索引查找

当连接条件对内表索引的前导列存在等值条件时，计划 SHALL 优先使用该索引查找内表行；
`EXPLAIN` MUST 显示该连接节点下的 `IndexScan` 与索引名；使用索引与全表扫描 MUST 返回相同结果。

#### Scenario: 内表索引查找

- **WHEN** `b.id` 有索引，执行 `EXPLAIN SELECT * FROM a JOIN b ON a.id = b.id`
- **THEN** 计划在 `b` 侧显示 `IndexScan`

#### Scenario: 结果等价

- **WHEN** 同一连接分别在强制索引与全表扫描下执行
- **THEN** 返回的行集合与顺序（有 `ORDER BY` 时）完全一致

#### Scenario: 无前导列条件

- **WHEN** 连接条件只引用内表非前导列
- **THEN** 内表使用 `SeqScan`，结果仍然正确

### Requirement: 代价化索引选择

索引使用 MUST 由代价比较决定，而不是「存在即使用」；计划器 MUST 在顺序扫描与候选索引之间选择代价更低者；
`EXPLAIN` MUST 输出所选路径的估算代价；统计信息缺失时 MUST 沿用 M2 的规则化回退。

#### Scenario: 低选择性选择全表

- **WHEN** 索引前导列条件匹配大部分行
- **THEN** 计划为 `SeqScan`

#### Scenario: 高选择性选择索引

- **WHEN** 索引前导列等值条件匹配极少行
- **THEN** 计划为 `IndexScan`

#### Scenario: 无统计信息回退

- **WHEN** 未执行 `ANALYZE` 且前导列有等值条件
- **THEN** 仍可选择索引，行为与 M2 一致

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
