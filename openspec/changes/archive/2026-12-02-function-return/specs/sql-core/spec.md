# Spec Delta

## ADDED Requirements

### Requirement: SQL 函数体 RETURN 写法

`CREATE [OR REPLACE] FUNCTION ... RETURNS ... [选项] RETURN expression` MUST 被接受，
并等价于 `AS 'SELECT expression'`。MUST 接受以下无执行语义的选项：
`PARALLEL {SAFE|UNSAFE|RESTRICTED}`、`[NOT] LEAKPROOF`、`COST n`、`ROWS n`、`WINDOW`。
函数重载仍 MUST 返回 `42723`（同名函数已存在）。

#### Scenario: RETURN 函数体

- **WHEN** 执行 `CREATE FUNCTION add1(n BIGINT) RETURNS BIGINT
  LANGUAGE SQL IMMUTABLE STRICT PARALLEL SAFE LEAKPROOF RETURN n + 1`
- **THEN** 创建成功，`SELECT add1(41)` 返回 `42`

#### Scenario: 同名函数

- **WHEN** 再次创建同名但参数类型不同的函数
- **THEN** 返回 `42723`，不静默覆盖
