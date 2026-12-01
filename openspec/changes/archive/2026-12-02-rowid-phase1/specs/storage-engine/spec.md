# Spec Delta

## ADDED Requirements

### Requirement: rowid 计数器的持久化

无主键表的 rowid 计数器 MUST 存储于 `!cat/rid/<table>`（i64 大端），
并与行写入在同一事务提交；事务回滚 MUST 回退计数器。
重新打开数据库后 MUST 继续递增，MUST NOT 复用已提交的 rowid。
计数器 MUST 包含在物理快照中；逻辑 dump/restore MAY 重新分配 rowid。

#### Scenario: 重启后继续递增

- **WHEN** 插入若干行后关闭并重新打开数据库，再插入
- **THEN** 新行的 rowid 大于此前所有 rowid，行数正确

#### Scenario: 回滚

- **WHEN** 插入事务回滚
- **THEN** 计数器回退，后续插入可使用被回滚的 rowid
