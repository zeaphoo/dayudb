# Spec Delta

## ADDED Requirements

### Requirement: ADD PRIMARY KEY / SET SCHEMA

空表 `ALTER TABLE ... ADD PRIMARY KEY (cols)` MUST 设置主键并标记 NOT NULL；
空表 `SET SCHEMA s` MUST 将表迁移到 `s.table` 并更新索引元数据。
非空表上述操作 MUST 返回 `0A000`。

#### Scenario: 空表加主键

- **WHEN** 对空表执行 `ADD PRIMARY KEY (id)` 后插入重复 id
- **THEN** 第二次插入返回 `23505`

#### Scenario: 空表移动 schema

- **WHEN** 对空表执行 `SET SCHEMA moved`
- **THEN** `moved.table` 可访问，原表名不存在
