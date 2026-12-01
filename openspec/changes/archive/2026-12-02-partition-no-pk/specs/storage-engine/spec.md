# Spec Delta

## ADDED Requirements

### Requirement: 分区子表的 rowid 计数器

无主键分区表的父表 MUST NOT 拥有 rowid 计数器；每个无主键子表 MUST 各自拥有
`!cat/rid/<child>` 计数器。创建分区时 MUST 初始化计数器；`TRUNCATE` 父表 MUST
重置所有子表计数器；`DROP TABLE ... CASCADE` MUST 删除子表计数器。
物理快照、CDC 与逻辑 dump/restore MUST 与普通无主键表一致地保留或重新分配计数。

#### Scenario: 父表插入不消耗父表计数器

- **WHEN** 向无主键分区父表插入若干行
- **THEN** 父表没有 `!cat/rid/<parent>`，每个子表计数器独立递增

#### Scenario: TRUNCATE 与重建

- **WHEN** 插入后 `TRUNCATE` 父表并再次插入
- **THEN** 子表计数器从 0 重置，重开数据库后仍不重复使用已提交 rowid
