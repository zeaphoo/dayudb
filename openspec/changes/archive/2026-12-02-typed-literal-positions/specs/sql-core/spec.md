# Spec Delta

## ADDED Requirements

### Requirement: 带类型字面量位置与 CAST 列名

`type 'literal'` 形式的求值错误 MUST 携带字符串字面量的字节位置，服务端输出 `LINE/caret`。
未显式起别名时，`CAST` 表达式的输出列名 MUST 为声明类型名（如 `bool`、`int4`、`text`）。

#### Scenario: 布尔字面量错误

- **WHEN** 执行 `SELECT bool 'test'`
- **THEN** 返回 `22P02` 且位置指向 `'test'`

#### Scenario: CAST 列名

- **WHEN** 执行 `SELECT 0::boolean`
- **THEN** 输出列名为 `bool`
