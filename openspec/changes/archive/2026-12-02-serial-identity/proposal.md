# Proposal: SERIAL 与 IDENTITY

## Why

ORM 迁移脚本的第一条 `CREATE TABLE` 几乎都带自增主键：

```
ERROR [42704]: type "serial" does not exist
```

`serial` 被当成用户类型解析，于是所有依赖自增主键的迁移在第一步就失败。
dayudb 已经有序列（`CREATE SEQUENCE`/`nextval`/`currval`/`setval`），
缺的只是建表语法与身份列语义。

## What Changes

- `SMALLSERIAL`/`SERIAL`/`BIGSERIAL` → `int2`/`int4`/`int8` 声明类型 + 自有序列
  `<table>_<column>_seq` + 默认值 `nextval(...)` + `NOT NULL`。
- `GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY [(START WITH n INCREMENT BY n)]`：
  同一套序列机制，`ALWAYS` 禁止显式写入/更新（`428C9`），
  `INSERT ... OVERRIDING SYSTEM VALUE` 放行；`OVERRIDING USER VALUE` 忽略显式值。
- `DROP TABLE`/`DROP COLUMN` 级联删除自有序列。
- 元数据 v10 保存 `OwnedSequence { name, identity, always }`，v9 及更早解码为无序列。
- 目录投影：`pg_get_serial_sequence`、`information_schema.columns.is_identity/identity_generation`、
  `pg_attribute.attidentity`（`a`/`d`）。

## Impact

- 受影响 capability：`sql-core`、`catalog-compat`。
- 兼容性：`SERIAL` 从报错变为可用；`GENERATED ALWAYS AS (expr) STORED` 仍按原语义解析。
- 存储：表元数据版本 9 → 10，向后兼容解码。
