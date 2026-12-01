# Spec Delta

## ADDED Requirements

### Requirement: CREATE TABLE AS

`CREATE TABLE [IF NOT EXISTS] name AS SELECT ...` MUST 按查询结果列建表，
并用查询行填充；列类型/声明类型来自查询投影。目标表 MUST 为无主键表（rowid）。
`IF NOT EXISTS` 且表已存在时 MUST 为空操作。源查询 MUST 受 SELECT 权限/RLS 约束。

#### Scenario: 复制查询结果

- **WHEN** 执行 `CREATE TABLE dst AS SELECT id, name FROM src`
- **THEN** `dst` 拥有与查询相同的列与行，`SELECT *` 列数为 2

#### Scenario: IF NOT EXISTS

- **WHEN** 目标表已存在并执行 `CREATE TABLE IF NOT EXISTS dst AS SELECT 1`
- **THEN** 语句成功且已有数据不变

### Requirement: 文本字面量的隐式转换与 varchar 空格

`INSERT`/`UPDATE` 中 `TEXT` 字面量赋给 `BIGINT`/`DOUBLE`/`NUMERIC` 列 MUST 按目标类型解析
（失败 `22P02`，越界 `22003`）。
`VARCHAR(n)`/`CHAR(n)` 输入超长但超出部分全为空格时 MUST 截断；否则 MUST 返回 `22001`。
一元 `+` MUST 被接受。

#### Scenario: 文本转数值

- **WHEN** 执行 `INSERT INTO t (n) VALUES (' 123 ')`（`n BIGINT`）
- **THEN** 写入 `123`

#### Scenario: varchar 尾随空格

- **WHEN** 向 `VARCHAR(4)` 写入 `'abcd    '`
- **THEN** 存储值为 `abcd`

#### Scenario: 一元加号

- **WHEN** 执行 `SELECT +1`
- **THEN** 返回 `1`
