# Spec Delta

## ADDED Requirements

### Requirement: 长事务上限

服务器 SHALL 支持可配置的 `max_txn_age`。事务从开始到当前时刻超过上限后，下一条语句
MUST 被拒绝、事务 MUST 被回滚并释放存储快照，SQLSTATE MUST 为 `25P03`。
该限制默认关闭；设置为 `0` 或 `None` 时 MUST NOT 生效。
`max_txn_age` 触发的事务回滚 MUST NOT 影响其他会话。

#### Scenario: 超限事务被回滚

- **WHEN** `max_txn_age = 40ms`，客户端 `BEGIN` 后空闲 80ms 再执行 `SELECT 1`
- **THEN** 返回 `25P03`，事务状态回到 `I`，后续语句正常执行

#### Scenario: 短事务不受影响

- **WHEN** `max_txn_age = 30s`，事务在 30 秒内提交
- **THEN** 提交成功

#### Scenario: 默认关闭

- **WHEN** 未配置 `max_txn_age`，事务长时间空闲后继续执行
- **THEN** 不返回 `25P03`
