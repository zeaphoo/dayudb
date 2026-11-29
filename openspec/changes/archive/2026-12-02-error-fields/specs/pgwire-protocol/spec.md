# Spec Delta

## ADDED Requirements

### Requirement: ErrorResponse 的扩展字段

`ErrorResponse` MUST 至少包含 `S`（severity）、`V`（severity 非本地化）、`C`（SQLSTATE）、
`M`（message）。当错误带有补充信息时 MUST 发送 `D`（detail）与 `H`（hint）；
当错误有语句位置时 MUST 发送 `P`，其值为**1-based 字符位置**（不是字节偏移）。

约束冲突 MUST 提供 `DETAIL`：
唯一/主键冲突为 `Key (col, ...)=(value, ...) already exists.`；
外键冲突为 `Key (col, ...)=(value, ...) is not present in table "parent".`；
非空冲突为 `Failing row contains (...).`。
类型不匹配（`42804`）MUST 提供
`HINT: You will need to rewrite or cast the expression.`。
不携带补充信息的错误 MUST NOT 发送空的 `D`/`H`。

#### Scenario: 唯一冲突的 DETAIL

- **WHEN** 表中已有 `id = 1`，再次插入 `id = 1`
- **THEN** `ErrorResponse` 的 `C` 为 `23505`，`D` 为 `Key (id)=(1) already exists.`

#### Scenario: 外键冲突的 DETAIL

- **WHEN** 插入的外键值在父表中不存在
- **THEN** `C` 为 `23503`，`D` 包含 `is not present in table "parent"`

#### Scenario: 类型不匹配的 HINT

- **WHEN** `INSERT INTO t(int_col) VALUES (TRUE)`
- **THEN** `C` 为 `42804`，`H` 为 `You will need to rewrite or cast the expression.`

#### Scenario: 语法错误的字符位置

- **WHEN** 执行包含多字节字符的非法语句（如 `SELECT '中' FRM t`）
- **THEN** `P` 是从 1 开始的字符下标，而不是字节偏移

#### Scenario: 无补充信息

- **WHEN** 执行未知参数 `SET no_such_param = 1`
- **THEN** `ErrorResponse` 不含 `D` 或 `H` 字段
