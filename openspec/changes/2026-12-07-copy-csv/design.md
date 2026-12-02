# Design: COPY CSV

## 解析

`COPY` 语句统一由 SQL 解析器解析成 `ast::CopyStatement`：

```rust
struct CopyStatement { table, columns, to: bool, path: Option<String>, options: CopyOptions }
```

`path = None` 表示 `STDIN`/`STDOUT`，由协议层接管；文件形式由执行器处理。
协议层通过 `dayudb_sql::parse_copy(sql)` 取得表/列/选项，不再自己扫描字符串
（旧的字符串扫描无法正确解析 `WITH (...)` 与带引号的选项）。

## 选项与默认值

| 选项 | 文本默认 | CSV 默认 |
| --- | --- | --- |
| `DELIMITER` | `\t` | `,` |
| `NULL` | `\N` | 空串 |
| `HEADER` | false | false |
| `QUOTE` | `"` | `"` |

`ESCAPE` 只接受与 `QUOTE` 相同（`""` 转义）；其他取值 `0A000`。

## 编解码

`crates/dayudb-sql/src/copy.rs`：

- `parse_text_line` / `write_text_line`：保持原文本格式（`\N`、`\t`、`\\` 等转义）。
- `parse_csv`：状态机，支持引号内分隔符/换行、`""` 转义、CRLF；未加引号且等于 `NULL`
  选项的字段为 NULL；未闭合引号 `22P04`。
- `write_csv_line`：NULL 输出 `NULL` 选项（默认空）；含分隔符/引号/换行或等于 NULL 选项
  的字段加引号，内部引号双写。

## 协议层

- `COPY ... FROM STDIN`：文本格式逐行插入（保持原行为）；CSV 先缓冲全部 `CopyData`
  再解析（引号内换行无法按行切分），最后逐条 `INSERT`。
- `COPY ... TO STDOUT`：按格式输出，`HEADER` 时先输出列名。
- 行插入仍走 `Session::execute("INSERT ...")`，错误映射为 `22P04`/SQLSTATE。

## 不承诺

`FORMAT binary`、`FORCE_QUOTE`/`FORCE_NOT_NULL`、`ENCODING`、`ON_ERROR`、CSV 的
`QUOTE`/`ESCAPE` 分离设置。以上均显式 `0A000`。
