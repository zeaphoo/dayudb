# Spec Delta

## ADDED Requirements

### Requirement: Schema 元数据键

Schema 元数据 MUST 存放于 `!cat/sc/<name>`（name、owner）；`public`/`main` 为内建。
带 schema 的对象名 MUST 以 `schema.table` 形式参与 catalog key 和行前缀。

#### Scenario: Schema 持久化

- **WHEN** 创建 schema 后重新打开数据库
- **THEN** schema 仍存在且对象可访问
