# jsonb Specification

## Purpose
定义 JSONB 的规范化表示与输出、路径访问与包含运算符、常用函数，以及目录元数据和磁盘编码的兼容要求。

## Requirements

### Requirement: JSONB 类型

服务器 SHALL 提供 `JSONB` 类型。值 MUST 以规范化形式保存与输出：对象键按字典序、数字归一化、
无多余空白。文本到 `JSONB` 的转换非法时 MUST 返回 `22P02`。
`JSONB` MUST 可以作为列类型、被索引、参与排序。

#### Scenario: 规范化输出

- **WHEN** 执行 `SELECT '{"b": 2, "a": 1, "n": 1.50}'::jsonb`
- **THEN** 输出 `{"a": 1, "b": 2, "n": 1.5}`

#### Scenario: 非法 JSON

- **WHEN** 执行 `SELECT '{oops}'::jsonb`
- **THEN** 返回 SQLSTATE `22P02`

### Requirement: JSONB 运算符

服务器 SHALL 支持 `->`（返回 JSONB 子元素）、`->>`（返回 TEXT）、`@>`（包含）、`?`（键存在）。
`->`/`->>` 的右操作数 MUST 支持对象键（TEXT）与数组下标（BIGINT，含负下标）。
左操作数为 NULL 或路径不存在时 MUST 返回 NULL。

#### Scenario: 取对象字段与数组元素

- **WHEN** `doc = {"tags": ["a", "b"]}`，执行 `doc -> 'tags' -> 1`
- **THEN** 返回 `"b"`；执行 `doc -> 'tags' ->> -1` 返回 `b`

#### Scenario: 包含与存在

- **WHEN** `doc = {"a": 1, "b": {"c": 2}}`
- **THEN** `doc @> '{"b": {"c": 2}}'::jsonb` 为真，`doc ? 'a'` 为真，`doc ? 'z'` 为假

### Requirement: JSONB 函数

服务器 SHALL 提供 `jsonb_typeof`、`jsonb_array_length`、`jsonb_build_object`、
`jsonb_extract_path`、`jsonb_extract_path_text`、`jsonb_pretty` 与 `to_jsonb`。
`jsonb_build_object` 的参数个数 MUST 为偶数，否则返回 `22023`。
`jsonb_array_length` 作用于非数组 MUST 返回 `42804`。

#### Scenario: 构造与取路径

- **WHEN** 执行 `jsonb_build_object('k', 1, 'v', 'text')`
- **THEN** 返回 `{"k": 1, "v": "text"}`；`jsonb_extract_path(doc, 'meta', 'depth')` 取出嵌套值

### Requirement: JSONB 元数据与编码兼容

`pg_attribute`/`information_schema.columns` MUST 报告 `jsonb`（OID 3802）。
行编码与索引 key MUST 使用 revisioned 编码（tag 12），旧数据 MUST 可读。

#### Scenario: 元数据

- **WHEN** 创建含 `JSONB` 列的表后查询 `information_schema.columns.udt_name`
- **THEN** 返回 `jsonb`
