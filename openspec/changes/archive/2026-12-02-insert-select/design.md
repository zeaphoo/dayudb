# Design: INSERT ... SELECT

## 1. AST

`ast::Statement::Insert` 增加 `query: Option<Box<Query>>`；`rows` 仅在 `VALUES` 时非空。
这样既有 `VALUES` 路径与所有匹配点无需重写。

## 2. 解析

`parse_insert` 在列清单与 `OVERRIDING` 之后：

- `DEFAULT VALUES` → 现有路径；
- `SELECT`/`(`/`VALUES` → `parse_query()`，写入 `query`；
- 其余报 `42601`。

## 3. 执行

`insert()` 在读取表元数据后：

```rust
let source_values: Option<Vec<Vec<Value>>> = query
    .map(|query| exec::execute_query(tx.as_read(), ctx, query, params).map(|r| r.rows))
    .transpose()?;
```

`execute_query` 在写入前完成，物化快照 ⇒ 自引用不会看到新行。
源行转换成 `Expr::Literal(value)` 后复用现有逐行循环，因此：

- 列映射、缺省列默认值、`coerce_column`、identity 校验、`ON CONFLICT`、`RETURNING`
  全部沿用同一实现；
- identity `ALWAYS` 在 `INSERT ... SELECT` 中同样要求 `OVERRIDING SYSTEM VALUE`。

列数不匹配沿用现有 `regexpressions.len() != targets.len()` → `42601`。

## 4. 权限与 RLS

源查询由 `execute_query` 执行，沿用 SELECT 权限与行级安全策略；
目标表写入沿用 INSERT 权限与 INSERT 策略。

## 5. 测试

`crates/dayudb/tests/insert_select.rs`：基本复制、列子集、列数不匹配、自引用、
identity/OVERRIDING、ON CONFLICT、RETURNING、源表 RLS。
