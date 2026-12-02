# 类型映射

dayudb 只有 **13 种规范类型**（canonical type）参与存储与计算，外加**数组列**
（元素类型为下列之一，存储为 PG 数组文本字面量）。DDL 里写的类型名会映射到规范类型，
但**声明类型与 typmod 保存在 Catalog**，目录视图（`\d`、`pg_attribute`、`information_schema`）
按声明类型输出。

## 1. 三层类型

| 层 | 含义 | 现状 |
| --- | --- | --- |
| 声明类型 | `CREATE TABLE` 里写的类型名、长度、精度 | 保存在 Catalog（表元数据 v10），如 `int4` / `varchar` + typmod |
| 目录类型 | `pg_attribute.atttypid`、`information_schema.columns.data_type` | 按声明类型输出 |
| 存储类型 | cell tag（行值）与 key 编码（主键/索引） | 始终是 13 种规范类型之一 |

例：`CREATE TABLE t (a INTEGER, b VARCHAR(20))` 存储都按规范类型（`BIGINT` / `TEXT`），
但 `pg_attribute` 报 `atttypid = 23` / `1043`，`\d` 显示 `integer` / `character varying(20)`。

**旧数据**：version 9 之前写入的表没有声明类型，按规范类型的默认名与 typmod 回报；
version 9 的表没有自有序列，解码为 `sequence = None`。

## 2. 规范类型与线协议

| 规范类型 | cell tag | PG 类型名 | OID | 二进制格式（服务端） |
| --- | --- | --- | --- | --- |
| `BIGINT` | 1 | `int8` | 20 | 8 字节大端有符号 |
| `DOUBLE PRECISION` | 2 | `float8` | 701 | 8 字节 IEEE-754 大端 |
| `NUMERIC(p,s)` | 5 | `numeric` | 1700 | PostgreSQL numeric 二进制格式 |
| `TEXT` | 3 | `text` | 25 | UTF-8 原始字节 |
| `BOOLEAN` | 4 | `bool` | 16 | 1 字节 0/1 |
| `DATE` | 6 | `date` | 1082 | 4 字节大端，自 1970-01-01 起的天数 |
| `TIME` | 7 | `time` | 1083 | 8 字节大端，当日微秒 |
| `TIMESTAMP` | 8 | `timestamp` | 1114 | 8 字节大端，epoch 微秒 |
| `TIMESTAMPTZ` | 9 | `timestamptz` | 1184 | 8 字节大端，UTC 微秒 |
| `INTERVAL` | 10 | `interval` | 1186 | micros(i64) + days(i32) + months(i32)（PG `interval_send` 布局） |
| `BYTEA` | 11 | `bytea` | 17 | 原始字节 |
| `JSONB` | 12 | `jsonb` | 3802 | 1 字节版本号 `1` + 规范化 UTF-8 文本（PG `jsonb_send`） |
| `UUID` | 13 | `uuid` | 2950 | 16 字节 |
| `TEXT[]` | 3（文本） | `text[]` | 1009 | `array_send` |
| `INTEGER[]` | 3（文本） | `int4[]` | 1007 | `array_send`，元素 int32 |
| `BIGINT[]` | 3（文本） | `int8[]` | 1016 | `array_send`，元素 int64 |
| `BOOLEAN[]` | 3（文本） | `bool[]` | 1000 | `array_send`，元素 1 字节 |
| `DOUBLE PRECISION[]` | 3（文本） | `float8[]` | 1022 | `array_send`，元素 float64 |

`NUMERIC` 的 `atttypmod` 为 `((precision << 16) | scale) + 4`，其余类型的 `atttypmod` 为 `-1`。

数组列的存储单元仍是**文本**（规范字面量 `{a,"b c",NULL}`），所以 cell tag 是 3；元素类型由
列类型/声明类型承载，写入时逐元素转换与校验（`int4` 范围 `22003`、非法元素 `22P02`）。
线协议文本格式就是该字面量；二进制格式按 PostgreSQL `array_send`：

```
int32 ndim=1 | int32 hasnull | uint32 elemtype | int32 dim | int32 lbound=1
( int32 len | payload )*        # len = -1 表示 NULL 元素
```

数组比较只支持 `=` / `<>`（按规范字面量，等价于逐元素相等）；`<`/`>`/`<=`/`>=` 与
`ORDER BY` 返回 `0A000`（PG 的数组排序是逐元素字典序，需要元素类型，不做半成品）。

运行期还有一个**不可存储**的数组类型 `Array(ArrayKind)`（`text[]`/`int8[]`/`bool[]`，
OID 1009/1016/1000），由 `array[...]` 与 `array_agg` 产生，只用于表达式与线协议文本格式。

**注意**：`RowDescription` 按**声明类型**上报 OID、typlen 与 typmod（`SELECT i4col` 报 `23`，
`VARCHAR(5)` 报 `1043` + typmod `9`），与目录视图、`format_type` 同源。
表达式结果没有声明类型，仍按规范类型上报（整数表达式为 `int8`/`20`，与 PG 的 `int4` 不同）。
二进制结果格式与 OID 对齐：`int2` 2 字节、`int4`/`oid` 家族 4 字节、`float4` 4 字节。

## 3. DDL 类型名折叠表

| DDL 写法 | 声明类型（元数据） | 存储类型 | typmod |
| --- | --- | --- | --- |
| `SMALLINT` / `INT2` | `int2` | `BIGINT` | -1 |
| `INT` / `INTEGER` / `INT4` | `int4` | `BIGINT` | -1 |
| `BIGINT` / `INT8` | `int8` | `BIGINT` | -1 |
| `REAL` / `FLOAT4` | `float4` | `DOUBLE` | -1 |
| `FLOAT` / `FLOAT(p)` / `FLOAT8` / `DOUBLE PRECISION` | `float4`（p ≤ 24）或 `float8` | `DOUBLE` | -1 |
| `NUMERIC(p,s)` / `DECIMAL(p,s)` | `numeric` | `NUMERIC(p,s)` | `((p << 16) | s) + 4` |
| `NUMERIC` / `DECIMAL`（无参数） | `numeric` | `NUMERIC(38,9)` | -1 |
| `TEXT` / `STRING` | `text` | `TEXT` | -1 |
| `VARCHAR[(n)]` / `CHARACTER VARYING[(n)]` | `varchar` | `TEXT` | `n+4`（无 n 时 -1） |
| `CHAR[(n)]` / `CHARACTER[(n)]` | `bpchar` | `TEXT` | `n+4`（无 n 时按 `character(1)`） |
| `NAME` / `REGCLASS` / `REGTYPE` / `REGPROC` / `REGNAMESPACE` / `REGROLE` | 同名 | `TEXT` | -1 |
| `BOOLEAN` / `BOOL` | `bool` | `BOOLEAN` | -1 |
| `DATE` | `date` | `DATE` | -1 |
| `TIME[(p)]` | `time` | `TIME` | p 或 -1 |
| `TIMESTAMP[(p)]` / `DATETIME` | `timestamp` | `TIMESTAMP` | p 或 -1 |
| `TIMESTAMPTZ[(p)]` / `TIMESTAMP WITH TIME ZONE` | `timestamptz` | `TIMESTAMPTZ` | p 或 -1 |
| `INTERVAL` | `interval` | `INTERVAL` | -1 |
| `BYTEA` / `BLOB` | `bytea` | `BYTEA` | -1 |
| `JSONB` | `jsonb` | `JSONB` | -1 |
| `JSON` | `json` | `JSONB` | -1 |
| `UUID` | `uuid` | `UUID` | -1 |
| `ENUM` / `DOMAIN` | 用户类型名 | `TEXT` | -1 |
| `SMALLSERIAL` / `SERIAL` / `BIGSERIAL` | `int2` / `int4` / `int8` | `BIGINT` | -1（附自有序列 `<table>_<column>_seq`） |
| `GENERATED ... AS IDENTITY` | 列声明的整数类型 | `BIGINT` | -1（附自有序列与 `attidentity`） |

不存在的类型：`ARRAY`（`int[]` 会被静默当成 `int`）、`money`、`bit`、`xml`、
`inet`/`cidr`/`macaddr`、`tsvector`、`range`/`multirange`、`composite`。

**声明类型会执行约束**（2026-12 起，BREAKING）：

| 声明 | 写入行为 | 显式 `CAST` |
| --- | --- | --- |
| `VARCHAR(n)` | 字符数 > n → `22001` | 截断到 n，不报错 |
| `CHAR(n)` | 去尾随空格；字符数 > n → `22001` | 去尾随空格后截断 |
| `SMALLINT` | 超出 -32768..32767 → `22003` | 越界 `22003` |
| `INTEGER` | 超出 -2^31..2^31-1 → `22003` | 越界 `22003` |
| `REAL` | 溢出 f32 范围 → `22003` | 溢出 `22003` |
| `NUMERIC(p,s)` | 半入舍入；整数位超限 → `22003` | 同左 |

**`CHAR(n)` 的已知偏离**：dayudb 不补空格、比较按文本语义（尾随空格有意义），
`length()` 返回去空格后的长度；PostgreSQL 会补齐并在比较时忽略尾随空格。

旧数据不受影响：越界值仍可读取与备份，只有再次写入或显式转换时才校验。

## 4. 字面量与隐式转换（当前实现）

这是目前最影响兼容性的部分。**字符串字面量没有 "unknown" 类型**，一律按 `TEXT` 处理：

| 场景 | 现状 | PostgreSQL |
| --- | --- | --- |
| `INSERT INTO t(d) VALUES ('2020-01-01')`（`d DATE`） | ✅ 按 `DATE` 解析 | ✅ |
| `WHERE d = '2020-01-01'` | ✅ | ✅ |
| `WHERE ts > '2020-01-01'` | ✅ | ✅ |
| `WHERE b`（`b BOOLEAN`） | ✅ | ✅ |
| `INSERT ... ('t'/'yes'/'off'/'1')`（`BOOLEAN`） | ✅ 接受 PG 布尔前缀 | ✅ |
| `BOOLEAN::TEXT` | ✅ 输出 `true`/`false` | ✅ |
| `INSERT INTO t(b) VALUES ('t')` | ✅ | ✅ |
| `WHERE d IN ('2020-01-01')` | ✅ | ✅ |
| `INSERT INTO t(n) VALUES ('1.5')`（`n NUMERIC`） | ✅ 按列精度舍入 | ✅ |
| `INSERT INTO t(u) VALUES ('…')`（`u UUID`） | ✅ | ✅ |
| `INSERT INTO t(j) VALUES ('{}')`（`j JSONB`） | ✅ | ✅（PG 也接受未知字面量） |
| `CAST('2020-01-01' AS DATE)` / `'2020-01-01'::date` | ✅ | ✅ |
| 常量文本与日期列比较（`text_col = date_col`） | ❌ `42804` | ❌ 也不允许（需要显式 `CAST`） |

赋值位置的转换规则在 `exec.rs` 的 `coerce`，比较与 `IN` 位置的字面量解析在
`cast_literal_to_peer`。这是 PostgreSQL `unknown` 语义的**窄实现**：只对「字符串字面量」
生效，不传播到函数参数与 `BETWEEN`。

## 5. 日期时间字面量

| 写法 | 现状 |
| --- | --- |
| `'2020-01-01'`、`'2020-01-01 10:00:00'` | 能被 `CAST` 解析 |
| `TIMESTAMP '2020-01-01 10:00:00'` | ✅ 类型前缀字面量（走显式 CAST） |
| `DATE '2020-01-01'` | ✅ |
| `INTERVAL '1 day'` | ✅ |
| `now()`、`current_timestamp`、`current_date` | ✅（`now()`/`current_timestamp` 为 UTC 的 `TIMESTAMPTZ`） |

## 6. 改类型（`ALTER COLUMN ... TYPE`）

支持 `ALTER TABLE ... ALTER COLUMN ... [SET DATA] TYPE <t> [USING expr]`：用旧类型解码行、
按 `USING` 表达式转换、重写行并重建索引；主键列类型变更会重写主键行键。
生成列不重算、统计信息不自动重建（需 `ANALYZE`）。`ADD COLUMN` 保留声明类型与 typmod。

## 7. 目录呈现

| 视图/函数 | 用法 |
| --- | --- |
| `pg_attribute.atttypid` / `atttypmod` | 声明类型的 OID 与 typmod |
| `format_type(oid, typmod)` | 渲染 `character varying(20)`、`numeric(10,2)`、`timestamp(3) without time zone` |
| `information_schema.columns` | `data_type`、`character_maximum_length`、`numeric_precision/scale`、`udt_name` |

`RowDescription` 与上述目录视图使用同一份声明类型（见第 2 节说明）。

## 8. 相关测试

- 行/键编码 round-trip：`crates/dayudb-encoding`、`crates/dayudb/tests/m1.rs`
- 类型 OID 与二进制格式：`crates/dayudb-server/tests/protocol.rs`
- 声明类型与目录呈现：`crates/dayudb/tests/type_fidelity.rs`
- 命名类型：`crates/dayudb/tests/m5j.rs`（`UUID`/`ENUM`/`DOMAIN`）
