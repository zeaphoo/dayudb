# Spec Delta

## ADDED Requirements

### Requirement: pg_input_error_info 表函数

`pg_input_error_info(text, type)` MUST 作为表函数返回一行四列
`message`、`detail`、`hint`、`sql_error_code`；输入可转换时 MUST 返回 0 行；
未知类型 MUST 返回 0 行。错误消息/错误码 MUST 与普通写入校验一致。

#### Scenario: 非法布尔输入

- **WHEN** 执行 `SELECT * FROM pg_input_error_info('junk', 'bool')`
- **THEN** 返回一行，`message` 为 `invalid input syntax for type boolean: "junk"`，
  `sql_error_code` 为 `22P02`

#### Scenario: 合法输入

- **WHEN** 执行 `SELECT * FROM pg_input_error_info('true', 'bool')`
- **THEN** 返回 0 行
