# Proposal: 数组列（ARRAY 列类型）

## Why

`INT[]` 列是 SQL 面剩下的唯一功能性大缺口（`docs/sql-surface.md` 的 ❌）。PG 重度应用
（标签、`text[]` 属性、`int[]` 关联 ID）与若干 ORM 迁移脚本会直接用到。运行期数组
（`array[...]`、`array_agg`、`unnest`、`= ANY`）已经以「规范文本字面量」存在，
缺的是列类型、写入校验、下标与线协议呈现。

## What Changes

- `ColumnType::Array(ArrayKind)` 可用于列定义；元素类型 v1 支持
  `text`/`int4`/`int8`/`bool`/`float8`（其他元素类型 `0A000`）。
- 存储：沿用既有「规范数组字面量 TEXT」表示，写入时按元素类型校验并规范化。
- 表达式：新增 `arr[i]` 下标（1-based，越界/NULL → NULL）；`array_length`/`cardinality`/
  `array_append`/`array_prepend`/`array_cat`/`array_to_string`。
- 线协议：`RowDescription` 报数组 OID（`int4[]`=1007、`text[]`=1009、`int8[]`=1016、
  `bool[]`=1000、`float8[]`=1022）；文本格式即 `{...}`；二进制格式按 PG `array_send`
  布局编解码。
- 明确不做（文档标注）：多维数组、数组排序比较（`<`/`>`/`ORDER BY`，报 `0A000`）、
  数组运算符 `@>`/`<@`/`&&`、切片、`array_position` 等其余函数、数组列上的索引前缀。

## Impact

- `crates/dayudb-catalog`（类型标签）、`dayudb-sql`（parser/exec/value）、
  `dayudb-server`（OID/二进制）、`docs/sql-surface.md`、`docs/type-mapping.md`、
  `docs/compatibility.md`。
- 存储格式：新增列类型标签 20–24，向后兼容（旧数据不含数组列）。
