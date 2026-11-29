# Spec Delta

## ADDED Requirements

### Requirement: 声明类型的写入约束

写入（`INSERT`/`UPDATE`/`COPY` 等价路径）MUST 按列的声明类型校验：
`VARCHAR(n)` 与 `CHAR(n)` 的字符数超过 `n` MUST 返回 `22001`；
`CHAR(n)` 存入前 MUST 去掉尾随空格；
`SMALLINT` 超出 -32768..32767、`INTEGER` 超出 -2^31..2^31-1 MUST 返回 `22003`；
`REAL` 转换后溢出 f32 范围 MUST 返回 `22003`；`NUMERIC(p,s)` MUST 按半入舍入并在整数位
超限时返回 `22003`。读取旧数据 MUST NOT 因越界而失败。

#### Scenario: VARCHAR 超长

- **WHEN** 向 `VARCHAR(5)` 列写入 `'abcdef'`
- **THEN** 返回 SQLSTATE `22001`，行不写入

#### Scenario: 边界内可写

- **WHEN** 向 `VARCHAR(5)` 写入 `'abcde'`、向 `CHAR(3)` 写入 `'ab'`
- **THEN** 两条都成功；`CHAR(3)` 存储值为 `ab`

#### Scenario: SMALLINT 越界

- **WHEN** 向 `SMALLINT` 写入 `32768` 或 `-32769`
- **THEN** 返回 SQLSTATE `22003`

#### Scenario: 旧数据仍可读

- **WHEN** 表在启用约束前已存在超长 `VARCHAR(5)` 值
- **THEN** `SELECT` 仍能读出该值，只有再次写入或显式转换才校验

### Requirement: 显式 CAST 的截断与范围

显式 `CAST(expr AS type)` MUST 遵循 PostgreSQL：转 `VARCHAR(n)`/`CHAR(n)` 时截断到 `n`
个字符且不报错；转 `SMALLINT`/`INTEGER` 越界 MUST 返回 `22003`；转 `REAL` 溢出 MUST 返回
`22003`；转 `NUMERIC(p,s)` MUST 舍入并在整数位超限时返回 `22003`。

#### Scenario: CAST 截断

- **WHEN** 执行 `SELECT CAST('abcdef' AS VARCHAR(3))`
- **THEN** 返回 `abc`，无错误

#### Scenario: CAST 越界

- **WHEN** 执行 `SELECT CAST(40000 AS SMALLINT)`
- **THEN** 返回 SQLSTATE `22003`

#### Scenario: CAST 数值精度

- **WHEN** 执行 `SELECT CAST('1.239' AS NUMERIC(4,2))`
- **THEN** 返回 `1.24`；`CAST(1234.5 AS NUMERIC(4,1))` 返回 SQLSTATE `22003`

### Requirement: CHAR(n) 的行为

`CHAR(n)`（`bpchar`）MUST 在写入时拒绝超长值并去掉尾随空格；`length()` MUST 返回去掉
尾随空格后的长度；比较 MUST 按文本语义（尾随空格有意义）。显示时 MUST NOT 补空格。
这是相对 PostgreSQL 的已知偏离，记录在 `docs/compatibility.md`。

#### Scenario: 尾随空格

- **WHEN** 向 `CHAR(3)` 写入 `'a  '` 并执行 `SELECT c, length(c) FROM t`
- **THEN** 返回 `a` 与 `1`

#### Scenario: 与字面量比较

- **WHEN** `CHAR(3)` 列存入 `'ab'` 后执行 `WHERE c = 'ab'`
- **THEN** 命中该行
