# Spec Delta

## ADDED Requirements

### Requirement: Schema 对象与限定名

`CREATE/ALTER/DROP SCHEMA` MUST 管理 schema 元数据；`schema.table` MUST 作为独立对象名，
未知 schema MUST `3F000`。`DROP SCHEMA` 在存在对象且非 CASCADE 时 MUST `2BP01`；
CASCADE MUST 删除该 schema 前缀下的表/视图/序列。内建 `public`/`main` MUST 不可删除。

#### Scenario: 同名表跨 schema

- **WHEN** 创建 `app` schema 与 `app.t`，再创建 public `t`
- **THEN** 两个 `t` 互不影响

#### Scenario: DROP SCHEMA

- **WHEN** `app` 下有表时执行 `DROP SCHEMA app`
- **THEN** `2BP01`；`DROP SCHEMA app CASCADE` 后 `SELECT * FROM app.t` 返回 `3F000`
