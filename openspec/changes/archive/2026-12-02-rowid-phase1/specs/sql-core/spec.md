# Spec Delta

## ADDED Requirements

### Requirement: 无主键表与隐藏 rowid

`CREATE TABLE` MUST 允许省略 `PRIMARY KEY`。无主键表的行 MUST 由隐藏的单调 `rowid`
标识；`SELECT *`、`t.*`、`RETURNING *` MUST NOT 暴露该 rowid。
无主键表的 `INSERT` MUST 分配新 rowid；`UPDATE`/`DELETE` MUST 按行键定位且行键不变。
`CREATE UNIQUE INDEX`、部分索引与 `ON CONFLICT` MUST 正常工作。
`TRUNCATE` MUST 重置 rowid 计数器；`DROP TABLE` MUST 删除计数器。
分区表无主键 MUST 返回 `0A000`；`ctid` 查询 MUST 返回明确错误（当前为列不存在）。
并发插入同一无主键表 MUST 产生唯一 rowid。

#### Scenario: 建表与增删改查

- **WHEN** 执行 `CREATE TABLE logs (at TEXT, msg TEXT)`，插入 3 行，更新 1 行，删除 1 行
- **THEN** 语句全部成功；`SELECT *` 只返回 `at`/`msg` 两列

#### Scenario: 唯一索引

- **WHEN** 无主键表上创建唯一索引并插入重复值
- **THEN** 返回 SQLSTATE `23505`

#### Scenario: TRUNCATE 与重建

- **WHEN** `TRUNCATE` 后重新插入，或 `DROP TABLE` 后重建同名表
- **THEN** 新行正常插入，计数从 0 重新开始

#### Scenario: 分区限制

- **WHEN** 执行 `CREATE TABLE p (id BIGINT) PARTITION BY RANGE (id)`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: 并发

- **WHEN** 4 个连接同时向同一无主键表插入
- **THEN** 全部成功，行数与插入次数一致，无重复 rowid
