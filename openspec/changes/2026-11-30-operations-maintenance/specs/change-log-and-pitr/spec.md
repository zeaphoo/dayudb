# Spec Delta

## ADDED Requirements

### Requirement: 变更日志清理与 CSN 水位

服务器 SHALL 支持删除 CSN 小于给定下界的变更日志；清理 MUST 在一个事务内完成。
清理前 MUST 把当前最大 CSN 写入 `!cat/meta/csn`，使进程重启后 CSN 继续单调递增，
MUST NOT 因日志被清空而复用旧 CSN。`current_csn` MUST 返回包含水位在内的最大值。

#### Scenario: 清理旧日志

- **WHEN** 当前最大 CSN 为 5，执行 `prune_changes(5)`
- **THEN** CSN 小于 5 的日志被删除，`changes(0)` 只返回 CSN ≥ 5 的条目

#### Scenario: 清理后 CSN 不回退

- **WHEN** 清空全部日志后重启进程并继续写入
- **THEN** 新分配的 CSN 大于清理前的最大值
