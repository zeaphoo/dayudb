# Proposal: `pg_input_error_info` 表函数

## Why

上游 `boolean`/`text` 使用 `SELECT * FROM pg_input_error_info('junk','bool')`
验证输入错误信息；此前该函数不存在，整段输出缺失。

## What Changes

- `pg_input_error_info(text, type)` 作为表函数返回 4 列：
  `message`、`detail`、`hint`、`sql_error_code`；
- 输入合法时返回 0 行；未知类型返回 0 行；
- 复用 `input_cast_type` 与现有 cast/声明类型校验，错误码与消息同普通写入一致。

## Impact

- 受影响 capability：`sql-core`。
- `pg_input_is_valid` 与 `pg_input_error_info` 共享类型映射。
