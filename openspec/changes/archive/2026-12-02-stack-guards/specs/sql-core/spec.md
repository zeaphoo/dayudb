# Spec Delta

## ADDED Requirements

### Requirement: 栈深度与数值溢出必须报错

查询、函数或 JSON 的嵌套超过实现上限时 MUST 返回 `54001`，MUST NOT 因栈溢出终止进程。
`BIGINT` 取负越界 MUST 返回 `22003`；`INTERVAL` 字面量数值溢出 MUST 返回 `22007`。

#### Scenario: 递归 SQL 函数

- **WHEN** 调用 `SELECT infinite_recurse()`（函数体再次调用自身）
- **THEN** 返回 `54001`，消息为 `stack depth limit exceeded`，服务器仍可用

#### Scenario: 深层 JSON

- **WHEN** 解析嵌套 2000 层的 JSON 文本
- **THEN** 返回 `54001`，进程不崩溃

#### Scenario: 深层括号

- **WHEN** 执行含 2000 层括号的表达式
- **THEN** 返回 `54001`

#### Scenario: 数值溢出

- **WHEN** 计算 `-(-9223372036854775808)` 或超范围 interval
- **THEN** 分别返回 `22003` / `22007`
