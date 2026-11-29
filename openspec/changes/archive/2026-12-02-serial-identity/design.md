# Design: SERIAL 与 IDENTITY

## 1. 语法

- `parse_declared_type` 识别 `smallserial`/`serial`/`bigserial`，返回
  `DeclaredColumnType { canonical: BigInt, declared: int2/int4/int8, serial: true }`。
- `parse_column_def` 的 `GENERATED` 分支先判断 `ALWAYS`/`BY DEFAULT` + `AS IDENTITY`，
  否则按原有的 `AS (expr) STORED` 处理。
- `INSERT` 解析 `OVERRIDING { SYSTEM | USER } VALUE`，存入 `ast::Insert.overriding`。

## 2. 元数据

`catalog::Column` 增加 `sequence: Option<OwnedSequence>`：

```rust
pub struct OwnedSequence { pub name: String, pub identity: bool, pub always: bool }
```

表元数据版本 9 → 10：末尾追加 `(index, name, identity, always)` 列表；
v9 解码时 `sequence = None`，旧表照常可读。

## 3. 建表

`create_table` 在写入 Catalog 前：

1. 校验类型是 `int2`/`int4`/`int8`、没有 `DEFAULT`；
2. 生成序列名 `<table>_<column>_seq`，`START WITH`/`INCREMENT BY` 取 identity 子句；
3. `catalog::create_sequence`，把列默认值设为 `nextval('<seq>')`、`NOT NULL` 置真，
   并写入 `OwnedSequence`。

`DROP TABLE`/`DROP COLUMN` 先删除列拥有的序列。

## 4. 写入

- `insert`：identity 列显式值 + `ALWAYS` + 没有 `OVERRIDING SYSTEM VALUE` → `428C9`
  （带 `DETAIL`/`HINT`）；`OVERRIDING USER VALUE` 时把显式值替换成默认值求值。
- `update`：`ALWAYS` 列只允许 `Expr::Default`，且 `SET id = DEFAULT` 走 `nextval`（与 PG 一致）。
- `INSERT ... DEFAULT VALUES` 与省略列都走列默认值。

## 5. 目录视图

- `pg_attribute.attidentity`：`a`/`d`/空。
- `information_schema.columns`：`is_identity`、`identity_generation`。
- `pg_get_serial_sequence`：按表名/列名查 `OwnedSequence`，返回 `main.<seq>`。

## 6. 限制

- identity 仅支持 `START WITH`/`INCREMENT BY`；`MINVALUE`/`MAXVALUE`/`CYCLE`/`CACHE` → `0A000`。
- `ALTER TABLE ... ALTER COLUMN ... ADD GENERATED` 未实现（`42601`/`0A000`）。
- `pg_get_serial_sequence` 返回 `main.` 前缀（PG 用 `public.`），已写入兼容性文档。

## 7. 测试

`crates/dayudb/tests/serial_identity.rs`：自增主键、声明类型、ALWAYS/BY DEFAULT、
`OVERRIDING`、更新限制、序列选项、级联删除、`is_identity`/`attidentity`。
