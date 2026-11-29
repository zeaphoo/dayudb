# Proposal: m5i-jsonb

## Why

PLAN 的 M5 把 `JSONB` 列为交付项：半结构化数据要用显式 `JSONB` 列承载，而不是退回文本拼接。
没有 `JSONB`，业务只能存 `TEXT` 再到应用层解析，既无法索引也无法用 SQL 过滤。

## What Changes

- 新增 `JSONB` 类型（`ColumnType::Jsonb` + `Value::Jsonb`），内部是规范化后的 JSON：
  对象键按字典序、数字用 `BigDecimal` 归一化（`1.50` → `1.5`）、无多余空白。
- 解析/输出：`'{"a":1}'::jsonb`、`jsonb::text`、`to_jsonb(x)`；非法 JSON 返回 `22P02`。
- 运算符：`->`（取子元素，返回 JSONB）、`->>`（返回 TEXT）、`@>`（包含）、`?`（键存在）；
  支持对象键与数组下标（含负下标）。
- 函数：`jsonb_typeof`、`jsonb_array_length`、`jsonb_build_object`、`jsonb_extract_path`、
  `jsonb_extract_path_text`、`jsonb_pretty`（规范化输出）。
- 索引与排序：`JSONB` 作为 key/索引列时按规范化文本编码，等值与范围比较稳定。
- 元数据：`pg_attribute`/`information_schema.columns` 报告 `jsonb`（OID 3802）。
- 新增 `crates/dayudb/tests/m5i.rs`。

**明确不做**：GIN 路径索引（`jsonb_path_ops`）、`#>`/`#>>`（依赖 `text[]` 字面量）、`jsonb_set`/
`jsonb_insert`、`jsonpath` 查询、`@?`/`@@`。

## Capabilities

### New Capabilities

- `jsonb`：`JSONB` 的表示、规范化、运算符、函数与索引行为。

## Impact

- 类型系统：新增 `ColumnType::Jsonb` 与 `Value::Jsonb`，编码 tag 12；
  排序 key 需要 `KeyPart::OwnedText`（运行期生成的规范化文本）。
- 词法/语法：新增 `->`、`->>`、`@>`、`?` 运算符（`-` 与 `->` 需最长匹配）。
- 协议：二进制格式按规范化文本发送。
- 风险：JSONB 的相等性按规范化文本判定（`1.0` 与 `1` 归一化后相等，与 PostgreSQL 的数值语义一致）；
  但 `0.10` 与 `0.1` 之外的极端精度写法未专门测试。
