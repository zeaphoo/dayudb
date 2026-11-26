# Spec Delta

## ADDED Requirements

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
