# Spec Delta

## ADDED Requirements

### Requirement: 运行期数组与集合返回函数

服务器 SHALL 支持 `array[...]` 构造器与运行期数组类型（元素为 text/bigint/boolean），
数组 MUST 以 PostgreSQL 文本格式（`{...}`）输出，且 MUST NOT 可存储为列类型。

`unnest(array)` 与 `generate_subscripts(array, 1)` 出现在 `SELECT` 列表时 MUST 展开为多行；
同一行有多个 SRF 时 MUST 按位置 zip，缺位补 `NULL`；输入空数组 MUST 产生 0 行；
其他非 SRF 表达式 MUST 在每一条展开行上重复。

#### Scenario: 展开数组

- **WHEN** 执行 `SELECT unnest(ARRAY[1, 2, 3])`
- **THEN** 返回三行 `1`、`2`、`3`

#### Scenario: 与其他列组合

- **WHEN** 执行 `SELECT id, unnest(ARRAY['x', 'y']) FROM t WHERE id = 1`
- **THEN** 返回两行，`id` 都为 `1`

#### Scenario: 空数组

- **WHEN** 执行 `SELECT unnest(ARRAY[])`
- **THEN** 返回 0 行

#### Scenario: 数组类型

- **WHEN** 对 `SELECT array_agg(name)` 执行 `Describe`
- **THEN** 列类型为 `text[]`（OID `1009`）

### Requirement: 数组聚合与量化比较

`array_agg(expr [ORDER BY key [DESC]])` SHALL 返回数组并 MUST 忽略 `NULL` 元素，排序 MUST 在
聚合内生效；`bool_and`/`bool_or` SHALL 忽略 `NULL`，全为 `NULL` 时返回 `NULL`。

`expr op ANY (array)` 与 `expr op ALL (array)` MUST 按三值逻辑求值：任一为真（ANY）或任一为假
（ALL）即可确定结果；否则若存在 `NULL` 元素返回 `NULL`，否则返回 `FALSE`/`TRUE`。

#### Scenario: 聚合排序

- **WHEN** 执行 `SELECT array_agg(name ORDER BY name DESC) FROM t`
- **THEN** 返回按名称降序的数组字面量

#### Scenario: ANY

- **WHEN** 执行 `SELECT id FROM t WHERE id = ANY (ARRAY[1, 3])`
- **THEN** 返回 `id` 为 1 或 3 的行

#### Scenario: 布尔聚合

- **WHEN** 执行 `SELECT bool_and(flag), bool_or(flag) FROM t`
- **THEN** 分别返回所有值都为真、任一值为真
