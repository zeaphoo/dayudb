# Spec Delta

## ADDED Requirements

### Requirement: ALTER COLUMN TYPE

`ALTER TABLE t ALTER [COLUMN] c [SET DATA] TYPE <type>` MUST 重写该列全部值、
更新声明类型与 typmod、并重建该表的索引。
转换 MUST 使用显式 `CAST` 语义；不满足目标声明类型时 MUST 返回 `22001`/`22003`
且整个操作回滚。主键列 MUST 返回 `0A000`；`USING` 子句 MUST 返回 `0A000`。

#### Scenario: 类型放宽

- **WHEN** 把 `INTEGER` 列改为 `BIGINT`
- **THEN** 原有值保留，`format_type` 返回 `bigint`，索引重建后可继续保证唯一性

#### Scenario: 收窄失败回滚

- **WHEN** 列中有 `'abcd'` 时执行 `ALTER COLUMN v TYPE VARCHAR(3)`
- **THEN** 返回 SQLSTATE `22001`，列类型与数据保持不变

#### Scenario: 主键与 USING

- **WHEN** 修改主键列类型，或使用 `USING` 表达式
- **THEN** 返回 SQLSTATE `0A000`
