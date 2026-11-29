# Proposal: RowDescription 按声明类型上报

## Why

`RowDescription` 现在按**规范类型**上报：`int2`/`int4` 列一律报 `int8`（20），
`varchar(n)` 报 `text`（25），`numeric(p,s)` 的 typmod 取自规范类型而不是声明的精度。
驱动据此选择二进制格式与参数类型，结果就是：

- asyncpg/psycopg 把 4 字节的 `int4` 当成 8 字节解析（或反过来拒绝）；
- ORM 的列类型推断与真实 schema 不一致；
- `format_type`/`pg_attribute` 已经按声明类型输出，两处信息互相矛盾。

## What Changes

- `ColumnInfo` 携带 `DeclaredColumn { name, modifier }`；表列投影时从 Catalog 复制，
  表达式结果为 `None`。
- `RowDescription` 的 type OID、typlen、typmod 改为：有声明类型时用声明类型
  （`int2`→21、`int4`→23、`varchar(n)`→1043 + `n+4`、`bpchar(n)`→1042、`numeric(p,s)`→1700），
  否则沿用规范类型映射。
- 二进制结果编码与上报的 OID 对齐：`int2` 2 字节、`int4`/`oid` 家族 4 字节、
  `float4` 4 字节；`varchar`/`bpchar` 与 `text` 相同。
- 二进制参数解析补齐 `oid` 家族（26/24/2205/2206/4089/4096）。
- 表达式结果（`SELECT 1`）仍按规范类型 `int8` 上报，并在文档标注。

## Impact

- 受影响 capability：`pgwire-protocol`（新增 1 条 requirement）。
- 代码：`dayudb-sql`（`ColumnInfo`/`ColumnMeta` 传播声明类型、公开 OID 映射）、
  `dayudb-server`（RowDescription、二进制编码/解码）。
- 兼容性：更接近 PG；依赖旧 OID 的客户端会看到正确的声明类型。
