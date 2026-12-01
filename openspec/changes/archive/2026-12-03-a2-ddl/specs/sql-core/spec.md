# Spec Delta

## ADDED Requirements

### Requirement: 主键变更与 DDL 迁移

`ALTER TABLE ... ADD PRIMARY KEY` MUST 支持非空表：MUST 校验主键列非 NULL 与值唯一，
MUST 把行键改写为编码后的主键并重建索引。`ALTER TABLE ... DROP CONSTRAINT <pkey>`
MUST 重新分配 rowid 并重建索引；被外键引用时 MUST 返回 `2BP01`，`CASCADE` 时
MUST 删除依赖外键。

#### Scenario: 非空表加主键

- **WHEN** 无主键表有 `(1, 'a')`、`(2, 'b')` 两行，执行
  `ALTER TABLE t ADD PRIMARY KEY (id)`
- **THEN** 可按主键查询/更新，重复主键返回 `23505`，NULL 返回 `23502`

#### Scenario: 删除主键

- **WHEN** 表有主键并存在数据，执行 `ALTER TABLE t DROP CONSTRAINT t_pkey`
- **THEN** 行仍可查询，允许插入重复原主键值，索引仍可命中

### Requirement: 列与约束 DDL

`ADD/DROP COLUMN IF [NOT] EXISTS` MUST 幂等；`RENAME CONSTRAINT` MUST 检测新旧名称
冲突；`VALIDATE CONSTRAINT` MUST 接受（所有约束始终校验）。
`ALTER COLUMN ... TYPE ... USING expr` MUST 用旧类型解码行、按表达式转换并按新类型
重写行与索引。

#### Scenario: USING 转换

- **WHEN** `v TEXT` 列包含 `'1'`、`'2'`，执行
  `ALTER TABLE t ALTER COLUMN v TYPE BIGINT USING v::BIGINT`
- **THEN** `sum(v)` 为 3，索引与后续写入按 BIGINT 工作

### Requirement: LIKE 选项不静默

`CREATE TABLE ... (LIKE source INCLUDING/EXCLUDING option)` 在未实现该选项时 MUST
返回 `0A000`，不得忽略选项继续建表。

#### Scenario: INCLUDING 明确报错

- **WHEN** 执行 `CREATE TABLE c (LIKE t INCLUDING DEFAULTS)`
- **THEN** 返回 `0A000`，不创建表
