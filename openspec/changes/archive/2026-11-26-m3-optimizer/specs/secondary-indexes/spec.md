# Spec Delta

## ADDED Requirements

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
