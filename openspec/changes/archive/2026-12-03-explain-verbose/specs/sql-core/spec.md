# Spec Delta

## ADDED Requirements

### Requirement: EXPLAIN VERBOSE

`EXPLAIN (VERBOSE)` MUST 被接受，并在计划中输出基础 `Output:` 行；
不再返回 `0A000`。

#### Scenario: VERBOSE

- **WHEN** 执行 `EXPLAIN (VERBOSE, COSTS OFF) SELECT id FROM t`
- **THEN** 结果包含 `Output: id`，语句成功
