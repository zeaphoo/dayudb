# Spec Delta

## ADDED Requirements

### Requirement: 求值错误位置与 PG 类型名

函数调用与 `||` 的求值错误 MUST 携带源码字节位置；服务端 MUST 输出 `LINE/caret`。
`length` 非文本参数 MUST 返回 `42883` 与 `function length(integer) does not exist`；
`||` 两侧皆非文本 MUST 返回 `42883`，类型名使用 `integer`/`numeric` 等 PG 名称并带 HINT。
`right(text, n)` 为负时 MUST 跳过前 `|n|` 个字符。

#### Scenario: length 位置

- **WHEN** 执行 `SELECT length(42)`
- **THEN** 错误位置指向 `length`，消息与 HINT 与 PG 一致

#### Scenario: 拼接错误

- **WHEN** 执行 `SELECT 3 || 4.0`
- **THEN** 返回 `operator does not exist: integer || numeric`，位置指向 `||`

#### Scenario: right 负数

- **WHEN** 执行 `SELECT right('abcdef', -2)`
- **THEN** 返回 `cdef`
