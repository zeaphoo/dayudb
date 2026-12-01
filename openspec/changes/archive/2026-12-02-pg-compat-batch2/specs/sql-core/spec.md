# Spec Delta

## ADDED Requirements

### Requirement: 嵌套块注释与 POSITION 语法

词法分析 MUST 支持 `/* ... /* ... */ ... */` 嵌套块注释。
`POSITION(needle IN haystack)` MUST 与 `position(haystack, needle)` 等价。

#### Scenario: 嵌套注释

- **WHEN** 执行 `SELECT /* outer /* inner */ still outer */ 1`
- **THEN** 返回 `1`

#### Scenario: POSITION

- **WHEN** 执行 `SELECT position('bc' IN 'abcd')`
- **THEN** 返回 `2`

### Requirement: DELETE 别名

`DELETE FROM table [AS] alias` MUST 使用别名解析过滤条件。
指定别名后引用原表名 MUST 返回 `42P01`，并给出指向别名的 HINT。

#### Scenario: 别名删除

- **WHEN** 执行 `DELETE FROM t AS d WHERE d.id = 2`
- **THEN** 删除对应行；`DELETE FROM t d WHERE t.id = 1` 返回 `42P01`

### Requirement: 布尔输入、布尔函数与文本转换

布尔文本输入 MUST 接受 `true/t/tr/tru`、`false/f/fa/fal/fals`、`yes/y/ye`、`no/n`、
`on`、`of/off`、`1/0`，忽略大小写与首尾空格；其他值 `22P02`。
整数显式转布尔时 `0` 为 false、非 0 为 true。
`booleq(a,b)`/`boolne(a,b)` MUST 返回布尔比较结果。
`boolean::text` MUST 输出 `true`/`false`。

#### Scenario: 布尔输入

- **WHEN** 执行 `SELECT bool 'yes'`、`SELECT bool 'off'`、`SELECT bool '   true   '`
- **THEN** 分别返回 `t`、`f`、`t`

#### Scenario: 布尔函数与转换

- **WHEN** 执行 `SELECT booleq(true, false)` 与 `SELECT true::text`
- **THEN** 返回 `f` 与 `true`

### Requirement: 文本拼接与表达式列名

`TEXT || 非文本` 与 `非文本 || TEXT` MUST 把非文本侧按文本输出（布尔用 `true`/`false`）；
两侧皆非文本仍 `42883`。未显式起别名时，函数表达式的输出列名 MUST 为函数名。

#### Scenario: 拼接

- **WHEN** 执行 `SELECT 'v: ' || 42` 与 `SELECT 'a' || true`
- **THEN** 返回 `v: 42` 与 `atrue`；`SELECT 1 || 2` 返回 `42883`

#### Scenario: 函数列名

- **WHEN** 执行 `SELECT char_length('abc')`
- **THEN** 结果列名为 `char_length`
