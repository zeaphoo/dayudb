# Spec Delta

## ADDED Requirements

### Requirement: CTAS 列名列表

`CREATE TABLE name (col1, col2, ...) AS <query>` MUST 用给定列名重命名查询投影；
列名数量与查询列数不一致 MUST 返回 `42601`；普通列定义语法 MUST 不受影响。

#### Scenario: 列名列表

- **WHEN** 执行 `CREATE TABLE ctv (v, h, i) AS VALUES ('a','x',1), ('b','y',2)`
- **THEN** 表列为 `v`/`h`/`i`，两行数据

#### Scenario: 数量不匹配

- **WHEN** 执行 `CREATE TABLE bad (a, b) AS SELECT 1`
- **THEN** 返回 `42601`
