# Spec Delta

## ADDED Requirements

### Requirement: LIMIT/OFFSET 变体

`LIMIT ALL` MUST 等价于无限制。`OFFSET` 与 `LIMIT` MUST 允许任意顺序。
`FETCH FIRST n ROW[S] ONLY` MUST 等价 `LIMIT n`。
`FETCH FIRST ... WITH TIES` MUST 返回 `0A000`。

#### Scenario: 顺序与 ALL

- **WHEN** 执行 `SELECT ... OFFSET 2 LIMIT 2` 与 `SELECT ... LIMIT ALL`
- **THEN** 分别返回跳过 2 行后的 2 行与全部行

#### Scenario: FETCH ONLY

- **WHEN** 执行 `SELECT ... FETCH FIRST 2 ROWS ONLY`
- **THEN** 返回 2 行；`WITH TIES` 返回 `0A000`
