# Spec Delta

## ADDED Requirements

### Requirement: portal 增量读取

对支持流式读取的查询（单表、无聚合/分组/`DISTINCT`/`ORDER BY`/`LIMIT`/`OFFSET`），
`Execute` 携带 `max_rows > 0` 时服务器 MUST 只读取并返回至多 `max_rows` 行，
`PortalSuspended` 之后的下一次 `Execute` MUST 从中断处继续，MUST NOT 重复或遗漏行。
`CommandComplete` 的行数 MUST 是该 portal 已发送的总行数。

#### Scenario: 三批读取

- **WHEN** 表中有 5 行，`Execute max_rows=2` 连续三次
- **THEN** 前两次返回 2 行并 `PortalSuspended`，第三次返回 1 行与 `CommandComplete` `SELECT 5`

#### Scenario: 不支持流式的查询

- **WHEN** 查询包含 `ORDER BY` 并 `Execute max_rows=1`
- **THEN** 允许物化后分批，行为与之前一致
