# Spec Delta

## ADDED Requirements

### Requirement: 类型字面量

`type 'literal'` MUST 按显式 CAST 语义解析，支持 `bool`、`int2`、`int4`、`int8`、
`float4`、`float8`、`numeric`、`text`、`varchar`、`char`、`uuid`、`jsonb`、
`date`、`time`、`timestamp`、`timestamptz`、`interval`、`bytea`。
带修饰符（如 `varchar(3) 'abcdef'`）MUST 使用 CAST 的截断/范围规则。
`numeric '1.50'` MUST 保留字面量的 scale。

#### Scenario: 布尔与整数

- **WHEN** 执行 `SELECT bool 't'`、`SELECT int2 '12'`、`SELECT int8 '12'`
- **THEN** 分别返回 `t`、`12`、`12`

#### Scenario: 越界

- **WHEN** 执行 `SELECT int2 '100000'`
- **THEN** 返回 SQLSTATE `22003`

#### Scenario: 带修饰符

- **WHEN** 执行 `SELECT varchar(3) 'abcdef'`
- **THEN** 返回 `abc`

### Requirement: EXPLAIN 选项

`EXPLAIN` MUST 接受括号选项：`ANALYZE`、`COSTS`（含 on/off）、`FORMAT TEXT`、
以及仅影响细节的 `BUFFERS`/`TIMING`/`SUMMARY`/`SETTINGS`/`WAL`。
`COSTS OFF` MUST 从计划行中省略 `rows`/`cost`。`VERBOSE` MUST 返回 `0A000`。
`getdatabaseencoding()` MUST 返回 `UTF8`。`UNLOGGED TABLE` MUST 按普通表创建。

#### Scenario: COSTS OFF

- **WHEN** 执行 `EXPLAIN (COSTS OFF) SELECT 1`
- **THEN** 输出包含 `Project` 且不含 `cost=`

#### Scenario: 未知选项

- **WHEN** 执行 `EXPLAIN (NONSENSE) SELECT 1`
- **THEN** 返回 SQLSTATE `0A000`
