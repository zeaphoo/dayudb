# physical-backup Specification

## Purpose
定义 KV 级物理快照的文件格式、在线导出与原子恢复，以及基于快照与变更日志的 PITR 重放和 CSN 语义。

## Requirements

### Requirement: KV 级物理快照

服务器 SHALL 支持从单个读快照导出全部原始 KV 到文件，并记录快照的 `base_csn`。
导出 MUST NOT 阻塞读写或要求写屏障。文件 MUST 包含格式版本、条目计数与 SHA-256 校验和；
校验失败时 `verify` 与恢复 MUST 返回错误，MUST NOT 静默接受损坏数据。

`BACKUP SNAPSHOT TO 'file'` MUST 仅允许超级用户执行；非超级用户 MUST 返回 `42501`。

#### Scenario: 在线备份

- **WHEN** 实例运行中（存在并发读写）执行 `BACKUP SNAPSHOT TO 'snap.bin'`
- **THEN** 备份成功，读请求不受影响，文件可通过 `verify` 校验

#### Scenario: 权限

- **WHEN** 普通角色执行 `BACKUP SNAPSHOT TO '...'`
- **THEN** 返回 `42501`

#### Scenario: 损坏文件

- **WHEN** 快照文件被篡改
- **THEN** `verify` 与恢复都返回错误

### Requirement: 恢复的原子性

恢复 MUST 只允许写入不存在的目录或空目录；MUST 先写入同级的临时目录，校验并写入成功后
再原子改名为目标目录。恢复失败时 MUST 删除临时目录，MUST NOT 留下部分恢复的目标库。
恢复 MUST 保留快照中的 Catalog、行、索引、序列、变更日志与 CSN 水位。

#### Scenario: 空目录恢复

- **WHEN** 从一个快照恢复到不存在的目录
- **THEN** 恢复成功后目标库的表、索引与数据与快照一致

#### Scenario: 非空目标

- **WHEN** 目标目录已有文件
- **THEN** 恢复被拒绝

#### Scenario: 恢复失败不留残留

- **WHEN** 快照在恢复过程中校验失败
- **THEN** 返回错误，目标目录不存在

### Requirement: 基于快照的 PITR

`export_changes` MUST 导出 CSN 大于下界的变更（可按 `--to-csn` 截断），
`replay_changes` MUST 按顺序重放，且 MUST 把变更写回变更日志、推进 CSN 水位，
使恢复后的库可以继续分配更大的 CSN。`--to-csn` MUST 只应用不晚于该 CSN 的变更。

#### Scenario: 快照 + 变更重放

- **WHEN** 基于 CSN `B` 做快照，之后产生新变更，导出 `since=B` 的变更并重放到恢复库
- **THEN** 恢复库包含新变更，且 `current_csn` 不小于源库

#### Scenario: 截断到指定 CSN

- **WHEN** 重放时指定 `--to-csn C`
- **THEN** 只应用 CSN ≤ C 的变更
