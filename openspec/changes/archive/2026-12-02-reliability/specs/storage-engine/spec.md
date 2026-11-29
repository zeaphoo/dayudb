# Spec Delta

## ADDED Requirements

### Requirement: 崩溃后一致性

进程在事务提交后立即中止（模拟掉电）时，已提交数据 MUST 在重启后可读，
MUST NOT 出现部分行或损坏的元数据；重启后 MUST 能继续读写。
默认 `max_txn_age` MUST 为 300 秒，显式设为 `0`/`None` 时关闭。
并发写入 MUST 保持唯一约束：同一唯一键的并发插入 MUST 至多成功一个。
`SERIAL`/identity 序列在并发下 MUST 产生唯一且不重复的值。

#### Scenario: 提交后中止

- **WHEN** 子进程插入若干行后在第 N 次提交后 abort，父进程重新打开数据库
- **THEN** 表可读、行数在 0..=N 之间、每行内容完整，并可继续插入

#### Scenario: 唯一约束竞争

- **WHEN** 8 个连接同时插入相同唯一值
- **THEN** 恰好一个成功，其余返回 `23505`

#### Scenario: 序列并发

- **WHEN** 4 个连接各插入 25 行自增主键
- **THEN** 共 100 行且 `id` 互不相同

#### Scenario: 默认长事务上限

- **WHEN** 使用默认配置打开数据库
- **THEN** `max_txn_age` 为 300 秒
