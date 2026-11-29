# Spec Delta

## ADDED Requirements

### Requirement: BETWEEN 与 ILIKE 与拼接

`BETWEEN a AND b` MUST 等价于 `x >= a AND x <= b`（边界含等号），`NOT BETWEEN` MUST 取反；
`BETWEEN SYMMETRIC` MUST 对两个边界排序后比较。
`ILIKE`/`NOT ILIKE` MUST 在大小写折叠后按 LIKE 规则匹配。
`||` MUST 拼接两个文本值；任一操作数为 NULL 时结果 MUST 为 NULL；
任一操作数不是文本 MUST 返回 `42883`。
`LIKE`/`ILIKE` 的 `ESCAPE` 子句 MUST 返回 `0A000`。

#### Scenario: BETWEEN 边界

- **WHEN** 执行 `SELECT 10 BETWEEN 1 AND 10` 与 `SELECT 11 BETWEEN 1 AND 10`
- **THEN** 分别返回真与假

#### Scenario: SYMMETRIC

- **WHEN** 执行 `SELECT 5 BETWEEN SYMMETRIC 10 AND 1`
- **THEN** 返回真

#### Scenario: ILIKE

- **WHEN** 执行 `SELECT 'ABC' ILIKE 'abc'`
- **THEN** 返回真

#### Scenario: 拼接

- **WHEN** 执行 `SELECT 'a' || 'b'` 与 `SELECT ('a' || NULL) IS NULL`
- **THEN** 分别返回 `ab` 与真；`SELECT 1 || 2` 返回 `42883`

#### Scenario: ESCAPE

- **WHEN** 执行 `SELECT 'a%b' LIKE 'a\%b' ESCAPE '\'`
- **THEN** 返回 SQLSTATE `0A000`
