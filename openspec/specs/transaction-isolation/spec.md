# transaction-isolation Specification

## Purpose
定义 M1 的事务隔离与并发控制对外行为：隔离级别如何选择、每个级别保证什么、保存点如何回滚、
行级锁如何等待与检测死锁，以及冲突时返回哪些错误码。

## Requirements

### Requirement: 隔离级别选择

dayudb SHALL 支持 `READ COMMITTED`（默认）与 `REPEATABLE READ`；`SERIALIZABLE` MUST 返回 `0A000`；
级别可通过 `BEGIN ISOLATION LEVEL ...` 或首条语句前的 `SET TRANSACTION ISOLATION LEVEL ...` 指定；
事务开始后再修改 MUST 返回 `25001`。

#### Scenario: 默认隔离级别

- **WHEN** 执行裸 `BEGIN` 后查询当前级别
- **THEN** 级别为 `READ COMMITTED`

#### Scenario: 显式指定

- **WHEN** 执行 `BEGIN ISOLATION LEVEL REPEATABLE READ`
- **THEN** 该事务内重复读取同一行返回相同结果

#### Scenario: 不支持的级别

- **WHEN** 执行 `BEGIN ISOLATION LEVEL SERIALIZABLE`
- **THEN** 返回 SQLSTATE `0A000`

### Requirement: READ COMMITTED 语义

`READ COMMITTED` 事务的每条语句 MUST 看到该语句开始时已提交的数据；事务内 MUST 读到自己的未提交写入；
MUST NOT 出现脏读；并发更新同一行时 MUST 通过行锁串行化，等待后仍冲突 MUST 返回 `40001`。

#### Scenario: 语句级快照

- **WHEN** 事务 A 两次执行相同查询，其间事务 B 提交了一行新数据
- **THEN** A 的第二次查询能看到 B 的新行

#### Scenario: 读己之写

- **WHEN** 同一事务先插入再查询该行
- **THEN** 查询返回该行

#### Scenario: 并发更新冲突

- **WHEN** 两个 RC 事务同时更新同一行
- **THEN** 一个成功，另一个等待后返回 `40001` 或成功（不产生丢失更新）

### Requirement: REPEATABLE READ 语义

`REPEATABLE READ` 事务 MUST 在事务开始时固定快照；同一事务内重复读取 MUST 返回相同结果；
写写冲突 MUST 在提交时返回 `40001`；MUST NOT 出现脏读与不可重复读。

#### Scenario: 可重复读

- **WHEN** 事务 A 先查询某行，事务 B 更新并提交该行，A 再次查询
- **THEN** A 两次读到相同值

#### Scenario: 写写冲突

- **WHEN** 两个 RR 事务读取同一行后都尝试更新并提交
- **THEN** 至少一个返回 `40001`，不静默覆盖对方写入

#### Scenario: 快照不包含未提交数据

- **WHEN** 事务 B 写入但未提交时，事务 A 查询
- **THEN** A 看不到 B 的写入

### Requirement: 保存点

`SAVEPOINT name`、`ROLLBACK TO [SAVEPOINT] name`、`RELEASE [SAVEPOINT] name` SHALL 控制事务内回滚点；
回滚到保存点 MUST 撤销该点之后的行与索引变更，并保留此前变更；不存在或已释放的保存点 MUST 返回 `3B001`；
无活动事务时使用 MUST 返回 `25P01`。

#### Scenario: 回滚到保存点

- **WHEN** 事务插入一行、建立保存点、再插入一行、回滚到保存点并提交
- **THEN** 只保留保存点之前的行，索引中也没有后一行的条目

#### Scenario: 释放保存点

- **WHEN** 建立保存点后执行 `RELEASE SAVEPOINT`
- **THEN** 再回滚到该名称返回 `3B001`

#### Scenario: 无事务使用保存点

- **WHEN** 未执行 `BEGIN` 就执行 `SAVEPOINT s`
- **THEN** 返回 SQLSTATE `25P01`

### Requirement: 行级锁与死锁检测

`SELECT ... FOR UPDATE` SHALL 获取排他行锁，`FOR SHARE` SHALL 获取共享行锁；
冲突锁 MUST 等待，等待超时 MUST 返回 `55P03`；检测到等待环 MUST 中止其中一个事务并返回 `40P01`；
锁 MUST 在提交或回滚时释放，`ROLLBACK TO SAVEPOINT` MUST NOT 释放已获取的锁。

#### Scenario: FOR UPDATE 阻塞写

- **WHEN** 事务 A 持有某行 `FOR UPDATE` 锁，事务 B 更新该行
- **THEN** B 等待，直到 A 提交后继续

#### Scenario: FOR SHARE 可并发读

- **WHEN** 两个事务对同一行执行 `FOR SHARE`
- **THEN** 两者都立即获得锁，不互相阻塞

#### Scenario: 死锁被检测

- **WHEN** 事务 A 锁行 1 等待行 2，事务 B 锁行 2 等待行 1
- **THEN** 其中一个返回 `40P01`，另一个成功继续

#### Scenario: 等待超时

- **WHEN** 行锁等待超过配置的 `lock_timeout`
- **THEN** 返回 SQLSTATE `55P03`，不无限等待

### Requirement: 中止事务行为

事务内语句失败后，事务 MUST 进入 aborted 状态；除 `ROLLBACK` 与 `ROLLBACK TO SAVEPOINT` 外，
后续语句 MUST 返回 `25P02`；`COMMIT` 一个 aborted 事务 MUST 等价于回滚并返回错误。

#### Scenario: 失败后拒绝语句

- **WHEN** 事务内一条语句因约束失败，随后执行 `SELECT`
- **THEN** 返回 SQLSTATE `25P02`

#### Scenario: 回滚后恢复

- **WHEN** aborted 事务执行 `ROLLBACK`
- **THEN** 事务结束，新事务可正常执行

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
