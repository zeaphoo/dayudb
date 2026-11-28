# Proposal: m5j-named-types

## Why

M5 的类型矩阵还差 `UUID`、`ENUM`、`DOMAIN`。这三个是业务 schema 的常见刚需：
主键用 `UUID`（分布式友好）、状态字段用 `ENUM`（取值受控）、金额/比率用 `DOMAIN`（带约束复用）。
缺了它们，迁移脚本基本跑不完。

## What Changes

- `UUID`：新类型 `ColumnType::Uuid` / `Value::Uuid`，输入规范化成小写 36 字符（接受无连字符写法），
  等值/范围/索引按规范化文本；非法输入 `22P02`；协议 OID 2950、二进制 16 字节。
- `ENUM`：`CREATE TYPE name AS ENUM ('a', ...)`、`DROP TYPE [IF EXISTS]`；
  列声明为枚举类型时存为 TEXT + 命名类型引用，写入值必须属于标签集（`22P02`）；
  `pg_type`/`pg_enum` 输出真实行；被列引用时 `DROP TYPE` 返回 `2BP01`。
- `DOMAIN`：`CREATE DOMAIN name AS type [NOT NULL] [DEFAULT expr] [CHECK (expr)]`、
  `DROP DOMAIN [IF EXISTS]`；列声明为域类型时解析成基类型，并把域的 `NOT NULL`/`DEFAULT`/
  `CHECK (VALUE ...)` 折叠到列（`VALUE` 重写成列名）；`pg_type` 输出 `typtype='d'`。
- 列声明遇到未知类型名时按命名类型解析（ENUM/DOMAIN），都不存在返回 `42704`。
- 元数据：`information_schema.columns.udt_name`/`data_type` 与 `pg_attribute.atttypid`
  报告命名类型；`pg_type` 增加枚举/域行。
- 逻辑备份：导出 `CREATE TYPE ... AS ENUM` 与 `CREATE DOMAIN ...`，列类型按命名类型输出，
  恢复后约束仍然生效。
- 新增 `crates/dayudb/tests/m5j.rs`。

**明确不做**：`ARRAY`（含 `text[]`）、`ALTER TYPE ... ADD VALUE`、`ALTER DOMAIN`、
枚举的自定义排序（当前按文本排序）、`CAST(x AS <enum|domain>)`（解析期无法查 Catalog）。

## Capabilities

### New Capabilities

- `named-types`：`UUID`、`ENUM`、`DOMAIN` 的表示、校验、元数据与备份契约。

## Impact

- 磁盘格式：`Table` 编码 7 → 8（追加命名类型引用段）；新增 `!cat/en/`、`!cat/dm/` 元数据。
- 执行：DML 增加枚举取值校验；域约束折叠进表级 `CHECK`。
- 兼容性：`pg_type`/`pg_enum` 从硬编码/空集变成真实数据，psql/JDBC 可读。
- 风险：域约束在 DDL 时折叠，`ALTER DOMAIN` 不会回填（未实现）；枚举排序按文本而非标签顺序，已记录。
