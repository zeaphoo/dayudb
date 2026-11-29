# Spec Delta

## ADDED Requirements

### Requirement: 单表查询的流式扫描

单表 `SELECT` 在不含聚合、`GROUP BY`、`HAVING`、`DISTINCT`、`ORDER BY` 与行锁时，
服务器 MUST 逐行读取存储并在读取过程中完成过滤与投影；存在 `LIMIT` 时 MUST 在取够行数后
停止读取剩余行，`OFFSET` MUST 通过逐行跳过实现。相关子查询（存在外层列上下文）MUST NOT
使用该路径。

#### Scenario: LIMIT 提前终止

- **WHEN** 表中有 1000 行，执行 `SELECT id FROM big LIMIT 1`
- **THEN** 只从存储读取 1 行

#### Scenario: OFFSET 逐行跳过

- **WHEN** 执行 `SELECT id FROM big LIMIT 2 OFFSET 5`
- **THEN** 从存储读取 7 行，返回第 6、7 行

#### Scenario: 过滤后提前终止

- **WHEN** 执行 `SELECT id FROM big WHERE id = 500 LIMIT 1`
- **THEN** 读到第 501 行即停止

#### Scenario: 需要排序时回退

- **WHEN** 执行 `SELECT id FROM big ORDER BY id DESC LIMIT 1`
- **THEN** 允许读取整表（物化排序），结果正确
