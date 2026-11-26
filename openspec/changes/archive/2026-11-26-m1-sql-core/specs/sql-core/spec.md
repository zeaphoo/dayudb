# Spec Delta

## ADDED Requirements

### Requirement: 扩展类型系统

除 M0 类型外，dayudb SHALL 支持 `NUMERIC(p,s)`、`DATE`、`TIME`、`TIMESTAMP`、`TIMESTAMPTZ`、
`INTERVAL` 与 `BYTEA`；类型 MUST 有明确的范围、精度与排序规则，超范围或精度不合法 MUST 返回
`22003`/`22007`/`22008` 等明确错误。

#### Scenario: NUMERIC 精度与舍入

- **WHEN** 向 `NUMERIC(6,2)` 列插入 `1234.567`
- **THEN** 存储值为 `1234.57`（四舍五入），查询原样返回

#### Scenario: NUMERIC 超范围

- **WHEN** 向 `NUMERIC(4,2)` 列插入 `1234.56`
- **THEN** 返回 SQLSTATE `22003`，不写入该行

#### Scenario: 时间类型精度

- **WHEN** 插入 `TIMESTAMP '2026-01-02 03:04:05.123456'`
- **THEN** 查询返回微秒精度值，不丢精度

#### Scenario: BYTEA 字节序

- **WHEN** 对 `BYTEA` 列执行 `ORDER BY`
- **THEN** 按无符号字节的字典序排序，`\x00` 小于 `\xff`

### Requirement: 显式类型转换

`CAST(expr AS type)` SHALL 支持文档化的转换矩阵；不允许的转换 MUST 返回 `42846`，
因值非法而失败 MUST 返回 `22P02`；隐式转换只允许不丢失信息的拓宽（如 `BIGINT → NUMERIC`、`DATE → TIMESTAMP`）。

#### Scenario: 合法转换

- **WHEN** 执行 `SELECT CAST('42' AS BIGINT)`
- **THEN** 返回 `42`

#### Scenario: 非法值

- **WHEN** 执行 `SELECT CAST('abc' AS BIGINT)`
- **THEN** 返回 SQLSTATE `22P02`

#### Scenario: 不支持的转换

- **WHEN** 执行 `SELECT CAST(TRUE AS DATE)`
- **THEN** 返回 SQLSTATE `42846`，错误信息说明两种类型

### Requirement: CHECK 约束

`CHECK (condition)` SHALL 在 `INSERT` 与 `UPDATE` 时逐行求值；条件结果为 `FALSE` MUST 返回 `23514`，
结果为 `NULL` MUST 视为通过；`CHECK` 内 MUST NOT 允许子查询、聚合或跨行引用。

#### Scenario: 违反检查

- **WHEN** 表定义 `CHECK (age >= 0)` 后插入 `age = -1`
- **THEN** 返回 SQLSTATE `23514`，整条语句不写入任何行

#### Scenario: NULL 通过

- **WHEN** 插入 `age = NULL` 且约束为 `age >= 0`
- **THEN** 插入成功

#### Scenario: 更新时校验

- **WHEN** 执行 `UPDATE ... SET age = -5` 且新值违反约束
- **THEN** 返回 `23514`，该行保持原值

### Requirement: 复合主键与复合唯一约束

`PRIMARY KEY (a, b)` 与 `UNIQUE (a, b)` SHALL 支持复合列；主键列 MUST 全部非空；
`UNIQUE` 中任一分量为 NULL 时 MUST 视为互不相等（与 PostgreSQL 一致）。

#### Scenario: 复合主键唯一

- **WHEN** 表 `PRIMARY KEY (a, b)` 已存在 `(1, 2)`，再插入 `(1, 2)`
- **THEN** 返回 SQLSTATE `23505`

#### Scenario: 复合唯一中的 NULL

- **WHEN** 唯一约束为 `(a, b)`，先后插入 `(1, NULL)` 与 `(1, NULL)`
- **THEN** 两次插入都成功

#### Scenario: 主键不允许 NULL

- **WHEN** 向复合主键的任一列插入 NULL
- **THEN** 返回 SQLSTATE `23502`

### Requirement: EXPLAIN

`EXPLAIN <statement>` SHALL 返回该语句的执行计划文本且 MUST NOT 执行语句、MUST NOT 修改数据；
计划 MUST 标明访问路径（`SeqScan` / `IndexScan`）、过滤、投影与排序等关键节点。

#### Scenario: 索引计划可见

- **WHEN** 对存在可用索引的查询执行 `EXPLAIN SELECT ...`
- **THEN** 输出包含 `IndexScan` 与该索引名

#### Scenario: 全表扫描计划

- **WHEN** 对没有可用索引的查询执行 `EXPLAIN`
- **THEN** 输出包含 `SeqScan`

#### Scenario: EXPLAIN 不执行语句

- **WHEN** 执行 `EXPLAIN INSERT INTO t VALUES (1)`
- **THEN** 返回计划文本，表中不新增行
