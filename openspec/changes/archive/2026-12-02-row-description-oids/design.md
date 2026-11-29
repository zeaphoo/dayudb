# Design: RowDescription 声明类型

## 1. 数据流

```
catalog::Column { declared_type, type_modifier }
  → exec::ColumnMeta { ty, declared: DeclaredColumn }
  → QueryResult.columns: ColumnInfo { ty, declared }
  → server::write_row_description(column_oid/column_size/column_modifier)
  → server::encode_binary(value, ty, oid)
```

- `DeclaredColumn { name: Option<String>, modifier: i32 }`，`None` 表示表达式结果。
- `table_column_meta` / 物化视图列 / `relation_columns` 用 `DeclaredColumn::from_catalog`。
- `SELECT *` 与普通列投影直接复制 `ColumnMeta.declared`；表达式投影保持 `None`。

## 2. OID 映射

复用 `catalog_views::declared_oid` / `declared_size`（与 `format_type`、`pg_attribute` 同源），
在 `dayudb-sql` 暴露为 `declared_oid(name, canonical)` / `declared_size(name, canonical)`。

| 声明 | OID | typlen | typmod |
| --- | --- | --- | --- |
| `int2` | 21 | 2 | -1 |
| `int4` | 23 | 4 | -1 |
| `int8` | 20 | 8 | -1 |
| `float4` | 700 | 4 | -1 |
| `varchar(n)` | 1043 | -1 | `n+4` |
| `bpchar(n)` | 1042 | -1 | `n+4` |
| `numeric(p,s)` | 1700 | -1 | `((p<<16)\|s)+4` |
| `oid` 家族 | 26/24/2205/2206/4089/4096 | 4 | -1 |
| 其它 | 规范类型映射 | 规范 | 规范（numeric 例外） |

## 3. 二进制对齐

`encode_binary(value, ty, oid)` 先按 OID 分支：21（2 字节）、23/26/24/2205/2206/4089/4096
（4 字节）、700（f32借）、1042/1043（文本）；其余走规范 `ty` 分支。

`parse_binary_parameter` 同步接受这些 OID。

## 4. 不改变的部分

- `ParameterDescription` 仍按推断的规范类型上报（参数没有声明列上下文）。
- 表达式结果（`SELECT 1`）报 `int8`（20），与 PG 的 `int4` 不同；写入
  `docs/compatibility.md` 的已知差异。
- 文本格式输出不变。

## 5. 测试

- 协议测试：声明类型 OID/typmod/typlen；`Describe`（statement/portal）与 `Execute` 一致。
- 协议测试：二进制 `int4` 4 字节、`float4` 4 字节。
- `crates/dayudb/tests/describe.rs`：`Session::describe` 返回的 `DeclaredColumn`。
