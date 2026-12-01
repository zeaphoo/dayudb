# Spec Delta

## ADDED Requirements

### Requirement: 格式化函数

数字 `to_char(value, pattern)` MUST 支持 `9`/`0`/`,`/`.`/`FM`/`S`/`MI`/`PL`/`PR`
的常用组合，并按模式补位、前导零、千分位与四舍五入。
`to_date`/`to_timestamp` MUST 支持 `YYYYMMDD`、`YYYY-MM-DD`、`YYYY/MM/DD`、
`DD-Mon-YYYY`、`Mon DD, YYYY`、`MM/DD/YYYY` 与 `HH24:MI[:SS]` 时间后缀。

#### Scenario: 数字格式

- **WHEN** 执行 `to_char(1234.5, '9999.99')` 与 `to_char(1234, '9,999')`
- **THEN** 分别返回 ` 1234.50` 与 ` 1,234`

#### Scenario: 日期掩码

- **WHEN** 执行 `to_date('09-Mar-2010', 'DD-Mon-YYYY')`
- **THEN** 返回 `2010-03-09`

### Requirement: 规划器 GUC 与 EXPLAIN

`enable_*`、`parallel_*`、`vacuum_cost_*`、`jit*`、`constraint_exclusion` MUST 被接受并
`SHOW` 回显；MUST 在文档中标注不改变实际计划。未知参数 MUST 返回 `42704`。
`EXPLAIN` MUST 输出 `Filter`、`Sort Key`、`Group Key`、`Hash Cond`、`Limit` 行。

#### Scenario: GUC 回显

- **WHEN** 执行 `SET enable_seqscan = off; SHOW enable_seqscan`
- **THEN** 返回 `off`

#### Scenario: EXPLAIN 细节

- **WHEN** 对带 WHERE/ORDER BY/LIMIT 的查询执行 `EXPLAIN`
- **THEN** 输出包含 `Filter`、`Sort Key`、`Limit` 行
