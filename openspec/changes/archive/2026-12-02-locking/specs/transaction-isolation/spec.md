# Spec Delta

## ADDED Requirements

### Requirement: 行锁等待策略

`SELECT ... FOR UPDATE|FOR SHARE` MUST 把行锁持有到事务结束。
`NOWAIT` MUST 在行已被其他事务锁定时返回 `55P03`；
`SKIP LOCKED` MUST 跳过已锁行且不等待。与 `LIMIT` 组合时 MUST 先跳过已锁行再截断。
`OF t` MAY 接受（当前仅支持单表查询）。
`ORDER BY` 后行锁 MUST 作用于排序后的同一批行。

#### Scenario: SKIP LOCKED 跳过已锁行

- **WHEN** 事务 A 锁住 `id = 1`，事务 B 执行 `SELECT ... ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED`
- **THEN** B 返回 `id = 2`（跳过已锁行）

#### Scenario: NOWAIT

- **WHEN** 行已被其他事务锁定并执行 `FOR UPDATE NOWAIT`
- **THEN** 返回 SQLSTATE `55P03`

#### Scenario: 锁释放后可获取

- **WHEN** 事务 A 回滚后，事务 B 再次执行 `SKIP LOCKED`
- **THEN** B 取到原来被锁的行

### Requirement: LOCK TABLE

`LOCK [TABLE] t[, ...] IN <mode> MODE [NOWAIT]` MUST 获取表级锁并持有到事务结束。
事务外执行 MUST 返回 `25P01`。`NOWAIT` 冲突 MUST 返回 `55P03`。
共享类模式（`ACCESS SHARE`/`ROW SHARE`）之间 MUST 兼容，其余模式按排他处理。

#### Scenario: 事务外

- **WHEN** 无事务时执行 `LOCK TABLE t IN ACCESS EXCLUSIVE MODE`
- **THEN** 返回 SQLSTATE `25P01`

#### Scenario: NOWAIT 冲突

- **WHEN** 另一事务持有 `ACCESS SHARE` 锁，执行 `LOCK TABLE t IN EXCLUSIVE MODE NOWAIT`
- **THEN** 返回 SQLSTATE `55P03`

#### Scenario: 共享锁兼容

- **WHEN** 两个事务都持有 `ACCESS SHARE` 锁
- **THEN** 两个 `LOCK TABLE` 都成功
