# Spec Delta

## ADDED Requirements

### Requirement: schema 规范名与 search_path

`public.x`、`main.x` 与裸名 `x` MUST 指向同一对象；其他 schema MUST 使用
`schema.x`。默认 `search_path` MUST 为 `"$user", public`，`$user` 在使用时展开。

#### Scenario: 未限定名按路径解析

- **WHEN** `CREATE SCHEMA s1; CREATE SCHEMA s2; SET search_path = s2, s1`
- **AND** 两个 schema 都有表 `t`
- **THEN** `SELECT ... FROM t` 命中 `s2.t`

#### Scenario: 空路径

- **WHEN** `SET search_path = ''` 后执行未限定读/写
- **THEN** 读返回 `42P01`，写返回 `3F000`

### Requirement: Schema DDL

`ALTER SCHEMA ... RENAME TO` MUST 在同一事务内迁移该 schema 下的表数据、索引、
rowid 计数器、统计、注释、授权、触发器、外键、分区关系、视图、物化视图、序列、
类型与函数；视图 SQL 和默认值中的 schema 限定名 MUST 同步重写。
`ALTER TABLE ... SET SCHEMA` MUST 支持非空表。`CREATE SCHEMA AUTHORIZATION role`
MUST 以 role 作为 schema 名。`DROP SCHEMA CASCADE` MUST 覆盖上述对象类型。

#### Scenario: rename 后读写

- **WHEN** schema `a` 中有表/索引/序列/视图/外键/分区，执行
  `ALTER SCHEMA a RENAME TO b`
- **THEN** `b` 下对象可查询/写入，`a` 不再存在，且重启后保持

### Requirement: Catalog schema 反射

`pg_namespace`、`pg_class.relnamespace`、`pg_tables.schemaname`、
`information_schema.tables.table_schema` MUST 反映真实 schema；`public` 的 OID
MUST 固定为 2200。

#### Scenario: pg_namespace 与 relnamespace

- **WHEN** `CREATE SCHEMA s; CREATE TABLE s.t (...)`
- **THEN** `pg_namespace` 有 `s`，`pg_class` 中 `relname='t'` 且
  `relnamespace = (SELECT oid FROM pg_namespace WHERE nspname='s')`
