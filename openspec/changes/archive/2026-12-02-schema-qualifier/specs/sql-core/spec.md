# Spec Delta

## ADDED Requirements

### Requirement: schema 限定符

对象名 SHALL 接受 `schema.name` 形式。`main` 与 `public` MUST 视为同一 schema 并解析到
同名对象；其他 schema 前缀 MUST 返回 SQLSTATE `3F000`，且 MUST NOT 回落到 `main` 下的同名对象。
超过两段的对象名 MUST 返回 `42601`。该规则 MUST 对读（`SELECT`）与写（`INSERT`/`UPDATE`/
`DELETE`/`MERGE`/`TRUNCATE`/DDL）一致生效。

`pg_catalog` 与 `information_schema` MUST 可用于读取目录视图；对它们执行写入或 DDL MUST
返回 `42501`。

#### Scenario: public 与 main 等价

- **WHEN** 执行 `CREATE TABLE public.t (id BIGINT PRIMARY KEY)` 后查询 `SELECT * FROM main.t`
- **THEN** 查询命中同一张表

#### Scenario: 未知 schema 不回落

- **WHEN** 已存在 `main.t`，执行 `SELECT * FROM other.t`
- **THEN** 返回 SQLSTATE `3F000`，不返回 `main.t` 的行

#### Scenario: 写入同样的校验

- **WHEN** 执行 `INSERT INTO other.t VALUES (1)` 或 `CREATE TABLE other.t (id BIGINT)`
- **THEN** 返回 SQLSTATE `3F000`，且不产生任何写入

#### Scenario: 三段名

- **WHEN** 执行 `SELECT * FROM a.b.c`
- **THEN** 返回 SQLSTATE `42601`

#### Scenario: 目录视图可读

- **WHEN** 执行 `SELECT relname FROM pg_catalog.pg_class` 与
  `SELECT table_name FROM information_schema.columns`
- **THEN** 两条查询都成功返回目录数据

#### Scenario: 目录 schema 只读

- **WHEN** 执行 `CREATE TABLE pg_catalog.t (id BIGINT)`
- **THEN** 返回 SQLSTATE `42501`，`pg_catalog` 中不出现该表

### Requirement: 限定名的作用范围

schema 限定符 MUST 作用于表、视图、物化视图、序列、索引、类型、域，以及触发器与策略的
所属表。索引名、序列名等非表对象同样 MUST 接受 `main`/`public` 前缀并拒绝其他前缀。

#### Scenario: 索引与序列

- **WHEN** 执行 `CREATE SEQUENCE public.s`、`CREATE INDEX public.i ON public.t (id)`
- **THEN** 两个对象都创建在 `main` 下，`DROP INDEX public.i` 可删除

#### Scenario: 别名与限定名

- **WHEN** 执行 `SELECT x.id FROM public.t AS x`
- **THEN** 查询成功，输出列限定符为 `x`
