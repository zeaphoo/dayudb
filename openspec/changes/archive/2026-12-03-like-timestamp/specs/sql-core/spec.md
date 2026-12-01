# Spec Delta

## ADDED Requirements

### Requirement: CREATE TABLE LIKE 与 to_timestamp

`CREATE TABLE ... (LIKE source, ...)` MUST 复制源表列名/类型/声明类型/not-null，
MUST NOT 复制默认值、约束、索引。`to_timestamp(numeric)` MUST 按 Unix 秒返回 timestamptz；
`to_timestamp(text, format)` MUST 支持 `YYYYMMDD`/`YYYY-MM-DD`/`YYYY-MM-DD HH24:MI:SS`。

#### Scenario: LIKE 列

- **WHEN** 执行 `CREATE TABLE dst (LIKE src, c BIGINT)` 并插入三列
- **THEN** dst 列顺序为 src 列 + c，类型保持一致

#### Scenario: to_timestamp

- **WHEN** 执行 `to_timestamp(0)` 与 `to_timestamp('20100309','YYYYMMDD')`
- **THEN** 返回 epoch 与 `2010-03-09 00:00:00`
