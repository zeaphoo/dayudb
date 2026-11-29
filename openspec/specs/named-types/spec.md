# named-types Specification

## Purpose
定义 UUID、ENUM、DOMAIN 三种命名类型的输入规范、约束折叠、列存储映射，以及目录元数据与备份恢复行为。

## Requirements

### Requirement: UUID 类型

服务器 SHALL 提供 `UUID` 类型。输入 MUST 接受带连字符与不带连字符的十六进制写法，
MUST 规范化成小写 36 字符形式；非法输入 MUST 返回 `22P02`。
`UUID` MUST 可作为列类型、主键、索引列与排序键；协议 OID MUST 为 2950、二进制格式 MUST 为 16 字节。

#### Scenario: 规范化

- **WHEN** 执行 `SELECT 'A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11'::uuid`
- **THEN** 返回 `a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11`

#### Scenario: 非法 UUID

- **WHEN** 执行 `SELECT 'not-a-uuid'::uuid`
- **THEN** 返回 SQLSTATE `22P02`

### Requirement: ENUM 类型

服务器 SHALL 支持 `CREATE TYPE name AS ENUM ('a', ...)` 与 `DROP TYPE [IF EXISTS] name`。
列可以声明为枚举类型；写入值 MUST 属于标签集合，否则 MUST 返回 `22P02`。
`pg_type` MUST 输出 `typtype='e'`，`pg_enum` MUST 输出每个标签（`enumsortorder` 为声明顺序）。
仍被列引用的枚举 MUST 不能被删除（`2BP01`）。

#### Scenario: 非法标签

- **WHEN** 枚举 `color` 只有 `red`/`green`，插入 `'purple'`
- **THEN** 返回 SQLSTATE `22P02`，表数据不变

#### Scenario: 删除被引用的枚举

- **WHEN** 表列类型为 `color` 时执行 `DROP TYPE color`
- **THEN** 返回 SQLSTATE `2BP01`

### Requirement: DOMAIN 类型

服务器 SHALL 支持 `CREATE DOMAIN name AS type [NOT NULL] [DEFAULT expr] [CHECK (expr)]`
与 `DROP DOMAIN [IF EXISTS] name`。列声明为域类型时 MUST 使用域的基类型，
并 MUST 应用域的 `NOT NULL`、`DEFAULT` 与 `CHECK`（表达式中的 `VALUE` MUST 绑定到该列）。
`pg_type` MUST 输出 `typtype='d'` 与 `typbasetype`。仍被列引用的域 MUST 不能被删除（`2BP01`）。

#### Scenario: 默认值与约束

- **WHEN** `CREATE DOMAIN positive AS BIGINT NOT NULL DEFAULT 1 CHECK (VALUE > 0)` 后建列并省略该列
- **THEN** 取值为 1；插入 `-1` 返回 `23514`；插入 `NULL` 返回 `23502`

### Requirement: 命名类型元数据与备份

`information_schema.columns.udt_name`/`data_type` 与 `pg_attribute.atttypid` MUST 报告命名类型。
逻辑备份 MUST 导出 `CREATE TYPE ... AS ENUM` 与 `CREATE DOMAIN ...`，列类型 MUST 按命名类型输出；
恢复后类型定义与约束 MUST 与原库一致。

#### Scenario: 备份还原

- **WHEN** 含 `UUID` 列、枚举列与域列的表被 `dump` 后 `restore` 到空库
- **THEN** 数据一致，且非法枚举值仍返回 `22P02`、违反域约束仍返回 `23514`
