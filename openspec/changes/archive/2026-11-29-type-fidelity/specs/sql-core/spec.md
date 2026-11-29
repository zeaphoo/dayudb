# Spec Delta

## ADDED Requirements

### Requirement: 声明类型与修饰符

`CREATE TABLE` 与 `ALTER TABLE ADD COLUMN` MUST 保留 PostgreSQL 声明类型与 `typmod`：
`SMALLINT`/`INTEGER`/`INT`/`INT4` 等整数别名映射到 `int2`/`int4`/`int8`，
`REAL`/`DOUBLE PRECISION`/`FLOAT(p)` 映射到 `float4`/`float8`，
`VARCHAR(n)`/`CHARACTER VARYING(n)` 映射到 `varchar` 且 `typmod = n + 4`，
`CHAR(n)`/`CHARACTER(n)` 映射到 `bpchar` 且 `typmod = n + 4`（省略长度时按 `character(1)`），
`NUMERIC(p,s)` 的 `typmod = ((p << 16) | s) + 4`，`TIMESTAMP(p)`/`TIME(p)` 的 `typmod = p`。
存储 MUST 继续使用规范类型，MUST NOT 因声明类型改变行编码或键编码。

#### Scenario: 长度修饰符被接受

- **WHEN** 执行 `CREATE TABLE t (a VARCHAR(20), b CHAR(5), c NUMERIC(10,2))`
- **THEN** 建表成功，三列分别记录 `varchar`/`bpchar`/`numeric` 与对应 typmod

#### Scenario: 省略长度

- **WHEN** 执行 `CREATE TABLE t (a VARCHAR, b CHAR)`
- **THEN** `a` 的 typmod 为 `-1`，`b` 按 `character(1)` 记录 typmod `5`

#### Scenario: 存储不受影响

- **WHEN** 向 `INTEGER` 列写入 `9223372036854775807`
- **THEN** 写入成功（存储仍是 8 字节规范类型），元数据仍显示 `integer`
