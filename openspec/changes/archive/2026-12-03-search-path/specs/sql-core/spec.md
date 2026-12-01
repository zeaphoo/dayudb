# Spec Delta

## ADDED Requirements

### Requirement: search_path 解析

`SET search_path` MUST 接受已存在 schema 列表；未知 schema MUST `3F000`。
未限定读对象 MUST 按 search_path 顺序解析；未限定写对象 MUST 落到第一个 schema。
`current_schema` MUST 返回 search_path 首项。

#### Scenario: 写入与读取

- **WHEN** 创建 schema `sp`、`SET search_path=sp`，创建并查询 `t`
- **THEN** 实际对象为 `sp.t`；切回 public 后未限定 `t` 不存在

#### Scenario: 未知 schema

- **WHEN** `SET search_path=missing`
- **THEN** 返回 `3F000`
