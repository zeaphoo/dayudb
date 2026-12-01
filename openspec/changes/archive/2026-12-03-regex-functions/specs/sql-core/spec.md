# Spec Delta

## ADDED Requirements

### Requirement: 字符串与正则函数

`split_part(text, delim, n)` MUST 按 1-based（负数从末尾）返回分段，n=0 `22023`。
`initcap` MUST 按单词首字母大写；`translate` MUST 按字符映射/删除。
`regexp_replace` MUST 支持替换与 `g`/`i` 标志。
`regexp_matches` MUST 作为 SRF 返回匹配数组，`g` 返回全部匹配。

#### Scenario: split_part/initcap

- **WHEN** 执行 `split_part('a,b,c', ',', 2)` 与 `initcap('hello world')`
- **THEN** 返回 `b` 与 `Hello World`

#### Scenario: regexp

- **WHEN** 执行 `regexp_replace('foobarbaz','b..','X')` 与
  `regexp_matches('foobarbequebaz','(foo)(bar)')`
- **THEN** 返回 `fooXbaz` 与 `{foo,bar}`
