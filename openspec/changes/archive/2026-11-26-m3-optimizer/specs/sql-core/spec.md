# Spec Delta

## ADDED Requirements

### Requirement: ANALYZE 语法

`ANALYZE` SHALL 支持可选表名与可选 `VERBOSE`（忽略语义）；多余参数 MUST 返回 `42601`；
`ANALYZE` 在显式事务内 MUST 与数据读取使用同一快照，统计写入在事务提交后生效。

#### Scenario: 无参数

- **WHEN** 执行 `ANALYZE`
- **THEN** 分析当前库全部表

#### Scenario: 指定表与 VERBOSE

- **WHEN** 执行 `ANALYZE VERBOSE t`
- **THEN** 分析表 `t`，不报错

#### Scenario: 非法参数

- **WHEN** 执行 `ANALYZE t extra`
- **THEN** 返回 SQLSTATE `42601`

### Requirement: EXPLAIN ANALYZE 语法

`EXPLAIN [ANALYZE] <statement>` SHALL 支持可选的 `ANALYZE` 关键字；
`EXPLAIN ANALYZE` 的语句限制见 `query-optimizer`；`EXPLAIN` 本身 MUST NOT 执行语句。

#### Scenario: 普通 EXPLAIN

- **WHEN** 执行 `EXPLAIN SELECT 1`
- **THEN** 返回计划文本，不产生副作用

#### Scenario: ANALYZE 关键字

- **WHEN** 执行 `EXPLAIN ANALYZE SELECT 1`
- **THEN** 返回计划与实际执行统计

#### Scenario: 不支持的格式选项

- **WHEN** 执行 `EXPLAIN (FORMAT JSON) SELECT 1`
- **THEN** 返回 SQLSTATE `0A000`
