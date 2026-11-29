# Spec Delta

## ADDED Requirements

### Requirement: 变更日志

每个写事务在提交时 MUST 把本次的全部数据写（`set`/`delete`）追加到变更日志，
日志的 key MUST 为 `/ns/main/db/main/!chg/{csn}/{seq}`，且 MUST 与数据在同一事务内提交。
CSN MUST 单调递增，日志顺序 MUST 与提交顺序一致。

#### Scenario: 写入产生日志

- **WHEN** 依次执行 `INSERT`、`UPDATE`、`DELETE`
- **THEN** 变更日志中出现对应 CSN 的条目，且 CSN 严格递增

#### Scenario: 回滚不产生日志

- **WHEN** 事务中写入后执行 `ROLLBACK`
- **THEN** 变更日志中没有该事务的条目

### Requirement: 变更日志读取

`Database::changes(since_csn, limit)` MUST 按 CSN 升序返回 `csn` 大于 `since_csn` 的条目，
每条 MUST 包含 `csn`、`sequence`、原始 `key` 与可选 `value`。
`Database::current_csn()` MUST 返回当前已提交的最大 CSN（没有写入时为 0）。

#### Scenario: 按 CSN 增量读取

- **WHEN** 先记录当前 CSN，再执行若干写入，然后用 `changes(since, ...)` 读取
- **THEN** 只返回新增的条目，且按 CSN 升序

### Requirement: PITR 重放

`Database::apply_changes(entries)` MUST 在单个事务内按给定顺序对目标库应用原始写
（`value = Some` 为写入、`None` 为删除），从而把「物理基线 + 日志」恢复到目标 CSN。
重放 MUST 可截断：只应用 `csn <= target` 的条目即得到该时间点的状态。

#### Scenario: 恢复到指定 CSN

- **WHEN** 在物理基线上重放 `csn <= N` 的条目
- **THEN** 目标库的数据与源库在 CSN N 时的数据一致，N 之后的写入不出现
