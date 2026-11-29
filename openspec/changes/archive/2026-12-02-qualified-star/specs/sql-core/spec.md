# Spec Delta

## ADDED Requirements

### Requirement: 限定星号

`SELECT qualifier.*` 与 `RETURNING qualifier.*` MUST 只展开限定符匹配的列，
顺序与来源列一致。`qualifier` 可以是表名或别名。没有匹配列时 MUST 返回 `42P01`。
`SELECT t.*, t.id` MUST 允许重复列。

#### Scenario: 别名展开

- **WHEN** 执行 `SELECT x.* FROM t AS x`
- **THEN** 返回 `t` 的全部列

#### Scenario: 连接中的限定星号

- **WHEN** 执行 `SELECT a.*, b.y FROM a JOIN b ON a.id = b.id`
- **THEN** 先返回 `a` 的全部列，再返回 `b.y`

#### Scenario: 未知限定符

- **WHEN** 执行 `SELECT missing.* FROM t`
- **THEN** 返回 SQLSTATE `42P01`

#### Scenario: RETURNING

- **WHEN** 执行 `INSERT ... RETURNING t.*`
- **THEN** 返回插入行的全部列
