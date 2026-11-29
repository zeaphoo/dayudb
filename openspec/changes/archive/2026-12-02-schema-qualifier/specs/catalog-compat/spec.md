# Spec Delta

## ADDED Requirements

### Requirement: 目录视图的 schema 限定名

目录视图 MUST 同时支持裸名与 `pg_catalog.` / `information_schema.` 限定名：
`pg_class` 与 `pg_catalog.pg_class` MUST 等价，`columns` 与 `information_schema.columns`
MUST 等价。限定名 MUST NOT 改变返回的列与行。

#### Scenario: 限定与裸名等价

- **WHEN** 分别执行 `SELECT count(*) FROM pg_class` 与 `SELECT count(*) FROM pg_catalog.pg_class`
- **THEN** 两次结果相同

#### Scenario: information_schema 限定

- **WHEN** 执行 `SELECT table_name FROM information_schema.tables`
- **THEN** 返回与 `SELECT table_name FROM tables` 相同的结果
