# Proposal: 协议错误字段（DETAIL / HINT / POSITION）

## Why

`ErrorResponse` 目前只有 `S`（severity）、`C`（SQLSTATE）、`M`（message），
`Error::Sql` 里虽然保存了 `position`，但只覆盖部分解析错误，且是**字节偏移**；
PG 的 `P` 是 1-based **字符**位置，多字节语句下客户端高亮会错位。

约束冲突只给一句 “duplicate key value …”，没有 PG 的
`DETAIL: Key (id)=(1) already exists.`；类型不匹配没有 `HINT`。
ORM/迁移工具依赖这些字段定位问题，缺失时只能人工复现。

## What Changes

- `Error::Sql` 增加 `detail` / `hint`，提供 `with_detail` / `with_hint` 构造器。
- 高频错误补齐字段：
  - `23505` 唯一/主键冲突：`DETAIL: Key (cols)=(values) already exists.`
  - `23503` 外键冲突：`DETAIL: Key (cols)=(values) is not present in table "parent".`
  - `23502` 非空冲突：`DETAIL: Failing row contains (...).`
  - `42804` 类型不匹配：`HINT: You will need to rewrite or cast the expression.`
- `ErrorResponse` 发送 `D`/`H`，并在有语句文本时把字节偏移转成 1-based 字符位置写入 `P`。
- 启动/握手阶段的错误（`write_error_raw`）行为不变。

## Impact

- 受影响 capability：`pgwire-protocol`（新增 1 条 requirement）。
- 代码：`dayudb-sql` 的 `Error` 与冲突构造点；`dayudb-server` 的错误序列化。
- 兼容性：只增加字段，不改变 SQLSTATE 与 message 语义。
