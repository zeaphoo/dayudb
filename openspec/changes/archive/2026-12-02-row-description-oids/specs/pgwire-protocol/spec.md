# Spec Delta

## ADDED Requirements

### Requirement: RowDescription 的声明类型

结果列来自表列时，`RowDescription` 的 type OID、typlen 与 typmod MUST 使用 Catalog 中
的声明类型：`int2`→`21`、`int4`→`23`、`int8`→`20`、`varchar(n)`→`1043` 且 typmod `n+4`、
`bpchar(n)`→`1042` 且 typmod `n+4`、`numeric(p,s)`→`1700` 且 typmod `((p<<16)|s)+4`、
`float4`→`700`。表达式结果没有声明类型时 MUST 沿用规范类型映射（整数表达式为 `int8`）。

二进制结果格式 MUST 与上报的 OID 一致：`int2` 为 2 字节、`int4` 与 `oid` 家族为 4 字节、
`float4` 为 4 字节；字符串类型为 UTF-8 文本。

#### Scenario: int4 与 int8

- **WHEN** 查询 `SELECT i, b FROM t`（`i INTEGER`、`b BIGINT`）
- **THEN** `RowDescription` 依次报 OID `23` 与 `20`

#### Scenario: 字符串与数值的 typmod

- **WHEN** 查询 `SELECT v, c, n FROM t`（`VARCHAR(5)`、`CHAR(3)`、`NUMERIC(10,2)`）
- **THEN** OID 为 `1043`/`1042`/`1700`，typmod 为 `9`/`7`/`655366`

#### Scenario: 二进制 int4

- **WHEN** 客户端以二进制格式读取 `INTEGER` 列
- **THEN** 每行该列的字节长度为 4，按大端 `i32` 解码后等于原值

#### Scenario: 表达式无声明类型

- **WHEN** 执行 `SELECT 1`
- **THEN** `RowDescription` 报 OID `20`（`int8`）
