# Spec Delta

## ADDED Requirements

### Requirement: rowid 计数器的快照与变更日志

rowid 计数器 MUST 位于表的行前缀之外（`!cat/rid/<table>`），以便物理快照与
变更日志按普通 KV 原样导出/重放。逻辑 dump MUST NOT 依赖计数器值；
restore 后 MUST 从 0 重新分配且不与已恢复行冲突。

#### Scenario: 快照/重放包含计数器

- **WHEN** 对无主键表做物理快照或导出变更并恢复
- **THEN** 计数器随之恢复，后续插入的 rowid 继续递增

#### Scenario: 逻辑恢复重新分配

- **WHEN** 对无主键表 dump 后 restore 到空库
- **THEN** 计数器从 0 开始，已恢复行仍可读且新插入不覆盖它们
