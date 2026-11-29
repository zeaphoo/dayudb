# Design: 错误字段

## 1. SQL 层

```rust
Error::Sql { sqlstate, message, detail: Option<String>, hint: Option<String>, position: Option<usize> }
```

- `Error::sql` / `Error::at` 默认 `None`；
- `with_detail` / `with_hint` 链式构造；
- `detail()` / `hint()` 访问器。

冲突详情构造函数：

```rust
fn key_detail(prefix: &str, columns: &[String], values: &[Value]) -> String
// "Key (a, b)=(1, 2) already exists."
```

## 2. 服务端

```rust
struct ErrorInfo { sqlstate, message, detail, hint, position }
impl ErrorInfo { fn from_sql(&dayudb::Error) -> Self; fn from_protocol(&ProtocolError) -> Self }
fn write_error(writer, info: &ErrorInfo, sql: Option<&str>) -> io::Result<()>
```

- `P` = `sql[..byte_pos].chars().count() + 1`；无 `sql` 时按 `byte_pos + 1` 回退（ASCII 等价）。
- 扩展协议在 `Parse`/`Bind`/`Execute` 处都能拿到语句文本，`fail_sql` 增加 `sql` 参数。
- `write_error_raw`（握手、认证）保持无 `D`/`H`。

## 3. 覆盖点

| 错误 | 位置 | 字段 |
| --- | --- | --- |
| `23505` 唯一约束 | `check_unique_constraints` | detail 列名+值 |
| `23505` 主键 | insert/update 冲突路径 | detail 主键列+值 |
| `23503` 外键 | `check_outgoing_foreign_keys` 两处 | detail 子表列+值+父表名 |
| `23502` 非空 | `validate_row` | detail 整行 |
| `42804` 类型不匹配 | `coerce` | hint |
| 词法/语法错误 | `Error::at` | position（已有）→ 服务端转字符下标 |

## 4. 测试

- 协议测试解析 `E` 消息的 `C`/`D`/`H`/`P` 字段；
- 多字节语句的 `P` 断言（`'中'` 占 3 字节、1 字符）；
- 无补充信息的错误不含 `D`/`H`。
