# Spec Delta

## ADDED Requirements

### Requirement: LIKE INCLUDING ALL

`CREATE TABLE ... LIKE ... INCLUDING ALL` MUST 复制默认值、CHECK、索引/主键/唯一约束、
identity 序列、生成列与表/列注释；`STATISTICS`/`STORAGE` 在没有对应元数据时 MUST 为
无操作；未知选项 MUST 返回 `0A000`。

#### Scenario: INCLUDING ALL

- **WHEN** 源表有 identity、生成列、CHECK、索引与注释，执行 `LIKE source INCLUDING ALL`
- **THEN** 新表插入可用 identity，生成列计算相同，CHECK/索引可用，注释可查

### Requirement: 分区 ATTACH/DETACH

`ALTER TABLE parent ATTACH PARTITION child FOR VALUES ...` MUST 校验父子列定义与边界，
已有行越界时 MUST 返回 `23514` 且不建立分区关系。
`DETACH PARTITION` MUST 解除关系并保留子表数据；`CONCURRENTLY`/`FINALIZE` MUST
返回 `0A000`。

#### Scenario: attach/detach

- **WHEN** 子表有越界行时 ATTACH
- **THEN** 返回 `23514`
- **AND** 删除越界行后 ATTACH 成功，父表查询包含子表；DETACH 后父表不再包含，子表数据仍在

### Requirement: DEFERRABLE 明确不支持

`DEFERRABLE` 或 `INITIALLY DEFERRED` MUST 返回 `0A000`；
`NOT DEFERRABLE INITIALLY IMMEDIATE` MUST 被接受。

#### Scenario: DEFERRABLE

- **WHEN** 执行 `ALTER TABLE t ADD CONSTRAINT c CHECK (id > 0) DEFERRABLE`
- **THEN** 返回 `0A000`
