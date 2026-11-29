# Spec Delta

## ADDED Requirements

### Requirement: 自增列的目录投影

`pg_get_serial_sequence(table, column)` MUST 返回该列自有序列的限定名
（`main.<sequence>`），没有序列时返回 `NULL`。
`information_schema.columns.is_identity` MUST 对 identity 列为 `YES`、其他列为 `NO`；
`identity_generation` MUST 为 `ALWAYS`/`BY DEFAULT`/空。
`pg_attribute.attidentity` MUST 为 `a`（ALWAYS）、`d`（BY DEFAULT）或空串。

#### Scenario: pg_get_serial_sequence

- **WHEN** 对 `SERIAL` 主键列调用 `pg_get_serial_sequence('t', 'id')`
- **THEN** 返回 `main.t_id_seq`

#### Scenario: identity 元数据

- **WHEN** 查询 `information_schema.columns` 与 `pg_attribute`
- **THEN** identity 列的 `is_identity` 为 `YES`、`attidentity` 为 `a`/`d`
