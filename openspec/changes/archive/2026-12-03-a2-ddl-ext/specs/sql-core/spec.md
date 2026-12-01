# Spec Delta

## ADDED Requirements

### Requirement: 扩展 DDL 迁移

`ALTER TABLE ... ADD COLUMN ... PRIMARY KEY/UNIQUE` MUST 在回填后建立约束；
主键列 `ALTER COLUMN ... TYPE [USING expr]` MUST 重写主键行键并重建索引。
`CREATE TABLE ... LIKE ... INCLUDING DEFAULTS/INDEXES` MUST 复制默认值、索引以及主键/
唯一约束；未实现的其他选项 MUST 返回 `0A000`。

#### Scenario: ADD COLUMN PRIMARY KEY

- **WHEN** 空表执行 `ALTER TABLE t ADD COLUMN id BIGINT PRIMARY KEY`
- **THEN** 后续重复 `id` 插入返回 `23505`

#### Scenario: LIKE INCLUDING

- **WHEN** 源表有默认值、主键与索引，执行
  `CREATE TABLE c (LIKE source INCLUDING DEFAULTS INCLUDING INDEXES)`
- **THEN** 新表有相同默认值、主键和索引定义，且数据从空开始

### Requirement: 约束有效性

`CHECK`/`FOREIGN KEY ... NOT VALID` MUST 跳过已有行校验但继续检查新写入；
`VALIDATE CONSTRAINT` MUST 校验已有行，成功后将 `pg_constraint.convalidated`
置 true，失败时保持 false。表元数据 MUST 持久化未校验约束集合，并兼容解码 v10
（视为全部已校验）。

#### Scenario: NOT VALID 与 VALIDATE

- **WHEN** 表已有违反 `n > 0` 的行，添加 `CHECK (n > 0) NOT VALID`
- **THEN** 添加成功、`convalidated = false`、新写入违反时返回 `23514`
- **AND** 修正旧行后 `VALIDATE CONSTRAINT` 成功，`convalidated = true`
