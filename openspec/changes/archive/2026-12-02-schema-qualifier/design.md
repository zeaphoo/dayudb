# Design: schema 限定符

## 1. 现状

- `parse_from_item`：`let mut name = self.ident()?; if self.eat_symbol(".") { name = self.ident()?; }`
  ——第一个标识符被丢弃，且不校验。
- `parse_insert` / `parse_update` / `parse_delete` / `parse_create_*` / `parse_alter` / `parse_drop`：
  只调用 `ident()`，遇到 `public.t` 时后续 token 多半触发 `42601`。
- `catalog_views::relation` 只匹配裸名（`pg_class`）与 `information_schema.` 前缀名。

## 2. 解析规则

新增两个辅助函数（`parser.rs`）：

```rust
fn object_name(&mut self) -> Result<String>        // 写路径与普通对象
fn read_object_name(&mut self) -> Result<String>   // FROM：额外允许目录 schema，保留限定名
```

共同逻辑：

1. 读第一段；没有 `.` → 直接返回。
2. 读第二段；若后面还有 `.` → `42601`（单数据库，不支持 `db.schema.table`）。
3. 前缀判定：
   - `main` / `public` → 返回第二段；
   - `pg_catalog` / `information_schema` → 读路径返回 `"schema.name"`，写路径 `42501`；
   - 其他 → `3F000`。

引号标识符保留大小写：`"public".t` 可用，`"PUBLIC".t` 视为不存在（`3F000`）。

## 3. 覆盖点

| 位置 | 函数 | 用哪个 helper |
| --- | --- | --- |
| FROM 表/函数 | `parse_from_item` | `read_object_name` |
| INSERT/UPDATE/DELETE/MERGE 目标 | `parse_insert`/`parse_update`/`parse_delete`/`parse_merge` | `object_name` |
| MERGE 源表 | `parse_merge` | `read_object_name` |
| TRUNCATE | `parse_statement` | `object_name` |
| CREATE TABLE / PARTITION OF 父表 | `parse_create_table` | `object_name` |
| CREATE/DROP VIEW、物化视图 | `parse_create_view`、`parse_drop` | `object_name` |
| CREATE/DROP SEQUENCE | 同上 | `object_name` |
| CREATE/DROP INDEX（索引名与表名） | `parse_create_index`、`parse_drop` | `object_name` |
| CREATE TYPE / DOMAIN | `parse_create` | `object_name` |
| ALTER TABLE | `parse_alter` | `object_name` |
| CREATE TRIGGER / POLICY 的所属表 | `parse_create_trigger`、`parse_create_policy` | `object_name` |
| DROP TRIGGER / POLICY 的所属表 | `parse_drop` | `object_name` |

触发器名、策略名、约束名、列名不是 schema 对象，继续用 `ident()`。

## 4. 目录视图

- `catalog_views::relation` 开头去掉 `pg_catalog.` 前缀；`information_schema.` 分支已存在。
- `load_relation` 对 `pg_catalog.pg_tables` 的特判保留。
- 限定名保留在 `Relation` 的列限定符里会影响 `t.*`/`t.c` 的匹配：解析阶段对
  `main`/`public` 已归一为裸名，因此不受影响；目录视图的限定符由 `relation_with` 用
  传入的 `alias` 决定，保持现有行为。

## 5. 错误码

| 场景 | SQLSTATE |
| --- | --- |
| 未知 schema（读写一致） | `3F000` |
| 目录 schema 上执行写入/DDL | `42501` |
| 三段及以上对象名 | `42601` |
| 合法 schema 内对象不存在 | `42P01` |

## 6. 测试

- `crates/dayudb/tests/schema_qualifier.rs`：
  `public`/`main` 等价、`other.t` 不回落、DML/DDL 一致、三段名、目录视图读写、
  索引/序列/视图/类型限定名、别名。
- `crates/dayudb-server/tests/protocol.rs`：`SELECT * FROM other.t` 的 `3F000` 经协议返回。
