# Design: m4d-catalog-compat

## Context

psql 的 `\d` 不是一条简单查询，而是一组 PostgreSQL Catalog 查询：先查 `pg_class`，
再查 `pg_attribute`/`pg_attrdef`，然后查 `pg_index`/`pg_constraint`，最后查继承、
发布、RLS、扩展统计等。JDBC/ORM 还会查询 `information_schema`。因此需要同时补
虚拟视图和这些查询使用的 SQL 子集。

## Goals / Non-Goals

**Goals:**

- `psql \d table`、`\dt`、`\di`、`\dv`、`\dn`、`\l`、`\df` 无错误执行。
- `information_schema.columns/tables/...` 能返回表、视图、序列、约束的基本信息。
- 不改变真实表/索引的存储与执行路径。

**Non-Goals:**

- 不实现权限、RLS 策略、发布订阅、继承、分区、扩展统计的真实语义；
  这些视图可以返回空集，但必须可查询。
- 不实现完整 PostgreSQL 正则语法；首版使用 Rust `regex` 兼容常用模式。
- 不实现 `COPY`、TLS、游标等其它 M4 能力。

## Decisions

### D1. 虚拟视图按需投影

`catalog_views::relation` 在 `load_relation` 中最先被调用；视图行由 `dayudb-catalog`
的 `list_tables` / `list_views` / `list_sequences` / `list_indexes` 即时生成。
不落盘，不参与事务可见性之外的额外状态。

### D2. 稳定 OID

对象 OID 由 `kind:name` 的 FNV-1a 哈希生成，保证同一进程内多次查询一致。
主键/唯一约束会生成虚拟索引和约束，供 psql 的 `pg_index`/`pg_constraint` 关联。

### D3. 视图只读

虚拟视图只用于 SELECT。对它们的 INSERT/UPDATE/DELETE 仍走普通表路径，
若不存在同名真实表则返回 `42P01`，避免误写 Catalog。

### D4. SQL 子集

- `CASE` 支持简单 CASE 与搜索 CASE。
- `~`/`!~` 使用 `regex` crate；非法模式返回 `2201B`。
- `OPERATOR(schema.op)` 解析为对应运算符；`COLLATE` 解析后忽略。
- `::` 作为 CAST 后缀；数组类型 `[]` 与下标 `[i]` 只用于元数据查询的解析，
  首版不实现数组值语义。
- `FROM function(...)` 解析为表函数占位；在空 Catalog 结果中不产生行。

## Risks / Trade-offs

- [虚拟视图覆盖真实同名表] → 当前在 `load_relation` 前只匹配固定 Catalog 名称；
  后续如需支持用户创建 `pg_*` 同名表，应在匹配前检查真实 Catalog。
- [OID 哈希碰撞] → 概率极低；测试覆盖表/索引/约束关联，后续可换成显式 OID 分配。
- [数组下标被忽略] → 仅满足 psql 查询解析，不承诺数组语义；数组能力留到后续里程碑。
