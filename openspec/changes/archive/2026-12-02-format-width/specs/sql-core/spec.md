# Spec Delta

## ADDED Requirements

### Requirement: format 宽度、精度与嵌套聚合

`format` MUST 支持 `%[n$][-0][width][.precision]s|I|L`；宽度/精度为 `*` 时 MUST
从参数读取；NULL 宽度/精度 MUST 按无宽度处理；负宽度 MUST 左对齐。
聚合函数 MUST 能作为标量函数参数参与聚合收集与求值，包括 `VARIADIC` 内的聚合。

#### Scenario: 宽度与对齐

- **WHEN** 执行 `SELECT format('>>%10s<<', 'Hello')` 与 `SELECT format('>>%-10s<<', 'Hello')`
- **THEN** 返回 `>>     Hello<<` 与 `>>Hello     <<`

#### Scenario: 参数宽度

- **WHEN** 执行 `SELECT format('>>%2$*1$L<<', 10, 'Hello')`
- **THEN** 返回 `>>   'Hello'<<`

#### Scenario: 聚合嵌套

- **WHEN** 执行 `SELECT format(string_agg('%s', ','), VARIADIC array_agg(v)) FROM t`
- **THEN** 每个非 NULL 值被格式化并用逗号连接
