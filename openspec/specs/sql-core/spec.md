# sql-core Specification

## Purpose
定义 M0 阶段对外可见的 SQL 行为：支持哪些语句、类型与 NULL 如何工作、错误如何以 SQLSTATE 表达。
规格只描述行为，不限定解析器或执行器的实现方式。

## Requirements

### Requirement: 表定义与删除

`CREATE TABLE` SHALL 支持列名、类型、`PRIMARY KEY`、`NOT NULL`、`UNIQUE` 与表级主键；
`DROP TABLE` SHALL 删除表定义及其全部行；两者 SHALL 支持 `IF NOT EXISTS` / `IF EXISTS` 语义。

#### Scenario: 创建带主键的表

- **WHEN** 执行 `CREATE TABLE users (id BIGINT PRIMARY KEY, name TEXT NOT NULL)`
- **THEN** 建表成功，后续插入可按 `id` 唯一检索

#### Scenario: 重复建表

- **WHEN** 表 `users` 已存在，再次执行不带 `IF NOT EXISTS` 的同名 `CREATE TABLE`
- **THEN** 返回 SQLSTATE `42P07`，已有表与数据不受影响

#### Scenario: 删除表后数据不可见

- **WHEN** 对已有数据的表执行 `DROP TABLE`
- **THEN** 该表不再出现在 Catalog 中，后续查询返回 SQLSTATE `42P01`

### Requirement: 标识符大小写规则

未加引号的标识符 MUST 折叠为小写；双引号标识符 MUST 保留大小写并支持任意字符；同一标识符的两种写法 MUST 被视为不同名称。

#### Scenario: 未加引号折叠

- **WHEN** 执行 `CREATE TABLE Users (...)` 后查询 `SELECT * FROM users`
- **THEN** 查询成功，因为两者都折叠为 `users`

#### Scenario: 引号保留大小写

- **WHEN** 创建表 `"Users"` 后查询 `users`
- **THEN** 返回 SQLSTATE `42P01`，说明 `users` 与 `"Users"` 是不同对象

### Requirement: 插入与约束

`INSERT` SHALL 支持列清单、多行 `VALUES`、`DEFAULT` 与 `NULL`；违反 `NOT NULL`、`UNIQUE`、`PRIMARY KEY` 时 MUST 整条语句失败且不留下部分行。

#### Scenario: 主键冲突

- **WHEN** 表中已存在 `id = 1`，再插入 `id = 1`
- **THEN** 返回 SQLSTATE `23505`，表中仍只有一行 `id = 1`

#### Scenario: 非空约束

- **WHEN** 向 `NOT NULL` 列插入 NULL 或省略该列
- **THEN** 返回 SQLSTATE `23502`，整条语句不插入任何行

#### Scenario: 多行插入原子性

- **WHEN** 一条 `INSERT ... VALUES (1), (2)` 中第二行违反约束
- **THEN** 第一行也不被写入

### Requirement: 查询、过滤与排序

`SELECT` SHALL 支持 `*`、列清单与列别名，`WHERE` 中的比较、`AND`/`OR`/`NOT`、`IS NULL`/`IS NOT NULL`，
`ORDER BY` 多列升降序，以及 `LIMIT`/`OFFSET`；M0 MUST NOT 支持 join、聚合、子查询与窗口函数。

#### Scenario: 过滤与排序

- **WHEN** 执行 `SELECT id, name FROM users WHERE id > 1 ORDER BY id DESC LIMIT 2`
- **THEN** 只返回满足条件的行，按 `id` 降序，最多两行

#### Scenario: NULL 比较

- **WHEN** 查询 `WHERE name = NULL`
- **THEN** 不返回任何行（三值逻辑），必须使用 `IS NULL` 才能匹配

#### Scenario: 不支持的语法

- **WHEN** 执行包含 `JOIN`、`GROUP BY` 或子查询的语句
- **THEN** 返回 SQLSTATE `0A000`，错误信息说明该能力尚未支持

### Requirement: 更新与删除

`UPDATE` 与 `DELETE` SHALL 支持 `WHERE` 条件并返回受影响行数；无 `WHERE` 时 SHALL 作用于全表；更新主键 MUST 维护唯一性约束。

#### Scenario: 条件更新

- **WHEN** 执行 `UPDATE users SET name = 'x' WHERE id = 1`
- **THEN** 只有 `id = 1` 的行被修改，返回受影响行数 1

#### Scenario: 全表删除

- **WHEN** 执行不带 `WHERE` 的 `DELETE FROM users`
- **THEN** 表中所有行被删除，返回受影响行数等于删除前行数

### Requirement: 显式事务

`BEGIN`、`COMMIT`、`ROLLBACK` SHALL 控制一个会话内的事务边界；未显式开启事务时，每条语句 MUST 自动提交；事务内语句失败后，事务 MUST 保持可继续执行或可回滚，不得静默提交部分结果。

#### Scenario: 回滚整组语句

- **WHEN** 执行 `BEGIN`、两条 `INSERT`、然后 `ROLLBACK`
- **THEN** 两条插入都不可见

#### Scenario: 自动提交

- **WHEN** 未执行 `BEGIN` 而直接执行一条成功的 `INSERT`
- **THEN** 语句返回后新会话立即可见该行

### Requirement: 类型与 NULL 语义

M0 SHALL 支持 `BIGINT`、`DOUBLE PRECISION`、`TEXT`、`BOOLEAN` 与 NULL；
类型不匹配时 MUST 返回 `42804` 或按明确文档化的隐式转换规则处理，不得静默截断；
布尔运算与比较 MUST 遵循 SQL 三值逻辑。

#### Scenario: 类型不匹配

- **WHEN** 向 `BIGINT` 列插入 `'abc'`
- **THEN** 返回 SQLSTATE `42804`，且不写入该行

#### Scenario: 三值逻辑

- **WHEN** 计算 `NULL AND FALSE` 与 `NULL OR TRUE`
- **THEN** 结果分别为 `FALSE` 与 `TRUE`

### Requirement: 错误码与错误信息

所有 SQL 错误 MUST 携带五字符 SQLSTATE，M0 至少覆盖 `42601`（语法）、`42P01`（表不存在）、
`42703`（列不存在）、`42P07`（表已存在）、`23505`（唯一冲突）、`23502`（非空）、
`42804`（类型不匹配）、`0A000`（不支持）、`40001`（事务冲突/重试）。

#### Scenario: 引用不存在的表

- **WHEN** 查询 `SELECT * FROM missing`
- **THEN** 返回 SQLSTATE `42P01`，错误信息包含对象名 `missing`

#### Scenario: 引用不存在的列

- **WHEN** 查询 `SELECT nope FROM users`
- **THEN** 返回 SQLSTATE `42703`，错误信息包含列名 `nope`

#### Scenario: 语法错误定位

- **WHEN** 执行 `SELECT FROM`
- **THEN** 返回 SQLSTATE `42601`，错误信息包含出错位置（行、列或字符偏移）

### Requirement: 扩展类型系统

除 M0 类型外，dayudb SHALL 支持 `NUMERIC(p,s)`、`DATE`、`TIME`、`TIMESTAMP`、`TIMESTAMPTZ`、
`INTERVAL` 与 `BYTEA`；类型 MUST 有明确的范围、精度与排序规则，超范围或精度不合法 MUST 返回
`22003`/`22007`/`22008` 等明确错误。

#### Scenario: NUMERIC 精度与舍入

- **WHEN** 向 `NUMERIC(6,2)` 列插入 `1234.567`
- **THEN** 存储值为 `1234.57`（四舍五入），查询原样返回

#### Scenario: NUMERIC 超范围

- **WHEN** 向 `NUMERIC(4,2)` 列插入 `1234.56`
- **THEN** 返回 SQLSTATE `22003`，不写入该行

#### Scenario: 时间类型精度

- **WHEN** 插入 `TIMESTAMP '2026-01-02 03:04:05.123456'`
- **THEN** 查询返回微秒精度值，不丢精度

#### Scenario: BYTEA 字节序

- **WHEN** 对 `BYTEA` 列执行 `ORDER BY`
- **THEN** 按无符号字节的字典序排序，`\x00` 小于 `\xff`

### Requirement: 显式类型转换

`CAST(expr AS type)` SHALL 支持文档化的转换矩阵；不允许的转换 MUST 返回 `42846`，
因值非法而失败 MUST 返回 `22P02`；隐式转换只允许不丢失信息的拓宽（如 `BIGINT → NUMERIC`、`DATE → TIMESTAMP`）。

#### Scenario: 合法转换

- **WHEN** 执行 `SELECT CAST('42' AS BIGINT)`
- **THEN** 返回 `42`

#### Scenario: 非法值

- **WHEN** 执行 `SELECT CAST('abc' AS BIGINT)`
- **THEN** 返回 SQLSTATE `22P02`

#### Scenario: 不支持的转换

- **WHEN** 执行 `SELECT CAST(TRUE AS DATE)`
- **THEN** 返回 SQLSTATE `42846`，错误信息说明两种类型

### Requirement: CHECK 约束

`CHECK (condition)` SHALL 在 `INSERT` 与 `UPDATE` 时逐行求值；条件结果为 `FALSE` MUST 返回 `23514`，
结果为 `NULL` MUST 视为通过；`CHECK` 内 MUST NOT 允许子查询、聚合或跨行引用。

#### Scenario: 违反检查

- **WHEN** 表定义 `CHECK (age >= 0)` 后插入 `age = -1`
- **THEN** 返回 SQLSTATE `23514`，整条语句不写入任何行

#### Scenario: NULL 通过

- **WHEN** 插入 `age = NULL` 且约束为 `age >= 0`
- **THEN** 插入成功

#### Scenario: 更新时校验

- **WHEN** 执行 `UPDATE ... SET age = -5` 且新值违反约束
- **THEN** 返回 `23514`，该行保持原值

### Requirement: 复合主键与复合唯一约束

`PRIMARY KEY (a, b)` 与 `UNIQUE (a, b)` SHALL 支持复合列；主键列 MUST 全部非空；
`UNIQUE` 中任一分量为 NULL 时 MUST 视为互不相等（与 PostgreSQL 一致）。

#### Scenario: 复合主键唯一

- **WHEN** 表 `PRIMARY KEY (a, b)` 已存在 `(1, 2)`，再插入 `(1, 2)`
- **THEN** 返回 SQLSTATE `23505`

#### Scenario: 复合唯一中的 NULL

- **WHEN** 唯一约束为 `(a, b)`，先后插入 `(1, NULL)` 与 `(1, NULL)`
- **THEN** 两次插入都成功

#### Scenario: 主键不允许 NULL

- **WHEN** 向复合主键的任一列插入 NULL
- **THEN** 返回 SQLSTATE `23502`

### Requirement: EXPLAIN

`EXPLAIN <statement>` SHALL 返回该语句的执行计划文本且 MUST NOT 执行语句、MUST NOT 修改数据；
计划 MUST 标明访问路径（`SeqScan` / `IndexScan`）、过滤、投影与排序等关键节点。

#### Scenario: 索引计划可见

- **WHEN** 对存在可用索引的查询执行 `EXPLAIN SELECT ...`
- **THEN** 输出包含 `IndexScan` 与该索引名

#### Scenario: 全表扫描计划

- **WHEN** 对没有可用索引的查询执行 `EXPLAIN`
- **THEN** 输出包含 `SeqScan`

#### Scenario: EXPLAIN 不执行语句

- **WHEN** 执行 `EXPLAIN INSERT INTO t VALUES (1)`
- **THEN** 返回计划文本，表中不新增行

### Requirement: ANALYZE 语法

`ANALYZE` SHALL 支持可选表名与可选 `VERBOSE`（忽略语义）；多余参数 MUST 返回 `42601`；
`ANALYZE` 在显式事务内 MUST 与数据读取使用同一快照，统计写入在事务提交后生效。

#### Scenario: 无参数

- **WHEN** 执行 `ANALYZE`
- **THEN** 分析当前库全部表

#### Scenario: 指定表与 VERBOSE

- **WHEN** 执行 `ANALYZE VERBOSE t`
- **THEN** 分析表 `t`，不报错

#### Scenario: 非法参数

- **WHEN** 执行 `ANALYZE t extra`
- **THEN** 返回 SQLSTATE `42601`

### Requirement: EXPLAIN ANALYZE 语法

`EXPLAIN [ANALYZE] <statement>` SHALL 支持可选的 `ANALYZE` 关键字；
`EXPLAIN ANALYZE` 的语句限制见 `query-optimizer`；`EXPLAIN` 本身 MUST NOT 执行语句。

#### Scenario: 普通 EXPLAIN

- **WHEN** 执行 `EXPLAIN SELECT 1`
- **THEN** 返回计划文本，不产生副作用

#### Scenario: ANALYZE 关键字

- **WHEN** 执行 `EXPLAIN ANALYZE SELECT 1`
- **THEN** 返回计划与实际执行统计

#### Scenario: 不支持的格式选项

- **WHEN** 执行 `EXPLAIN (FORMAT JSON) SELECT 1`
- **THEN** 返回 SQLSTATE `0A000`

### Requirement: 输出列位置序号

`GROUP BY` 与 `ORDER BY` 中的整数常量 MUST 按输出列位置解析（从 1 开始）；
位置超出输出列数 MUST 返回 `42P10`；`GROUP BY` 引用聚合表达式 MUST 返回 `42803`。

#### Scenario: GROUP BY 序号

- **WHEN** 表中有 `alice` 两行、`bob` 一行，执行 `SELECT name, count(*) FROM t GROUP BY 1`
- **THEN** 返回两组：`alice` 计数 `2`、`bob` 计数 `1`

#### Scenario: ORDER BY 序号

- **WHEN** 执行 `SELECT name, id FROM t ORDER BY 2 DESC`
- **THEN** 结果按第二列 `id` 降序排列

#### Scenario: 序号越界

- **WHEN** 执行 `SELECT id FROM t ORDER BY 2`
- **THEN** 返回 `42P10`

#### Scenario: GROUP BY 聚合表达式

- **WHEN** 执行 `SELECT count(*) FROM t GROUP BY count(*)`
- **THEN** 返回 `42803`

### Requirement: 未支持的 SQL 构造必须报错

尚未实现的 SQL 构造 MUST 返回错误：不支持的功能 `0A000`，无法解析的语法 `42601`，
未知函数 `42883`。服务器 MUST NOT 静默忽略子句或返回近似结果。

#### Scenario: 窗口函数

- **WHEN** 执行 `SELECT row_number() OVER (ORDER BY id) FROM t`
- **THEN** 返回 `0A000`，不返回恒为 `1` 的列

#### Scenario: 无 OVER 的窗口函数

- **WHEN** 执行 `SELECT row_number() FROM t`
- **THEN** 返回 `0A000`

#### Scenario: 未支持的语法

- **WHEN** 执行 `SELECT id FROM t ORDER BY id LIMIT ALL`
- **THEN** 返回 `42601`

### Requirement: 事务内错误与中止

显式事务内任一条非事务控制语句失败后，事务 MUST 进入 aborted 状态；后续语句 MUST 返回
`25P02`，只有 `ROLLBACK` 与 `ROLLBACK TO` 可以继续。隐式事务内的错误 MUST 由服务端整体回滚，
MUST NOT 让会话停留在 aborted。

#### Scenario: 显式事务内查询失败

- **WHEN** 执行 `BEGIN` 后执行 `SELECT * FROM missing`，再执行 `SELECT 1`
- **THEN** 第二条查询返回 `25P02`，直到 `ROLLBACK`

#### Scenario: 隐式事务失败不污染会话

- **WHEN** Simple Query 串内一条语句失败，随后客户端发送新的查询
- **THEN** 新查询正常执行，`ReadyForQuery` 为 `I`

### Requirement: 字面量按目标类型解析

字符串字面量（`'...'`）在赋值与比较位置 MUST 按另一侧的目标类型解析，覆盖
`DATE`、`TIME`、`TIMESTAMP`、`TIMESTAMPTZ`、`BOOLEAN`、`UUID`、`JSONB`；
无法解析时 MUST 返回 PostgreSQL 对应错误：日期时间为 `22007`，布尔为 `22P02`。

#### Scenario: 插入日期字面量

- **WHEN** 向 `DATE` 列执行 `INSERT INTO t (d) VALUES ('2020-01-01')`
- **THEN** 插入成功，`d` 为 `2020-01-01`

#### Scenario: 比较日期字面量

- **WHEN** 执行 `SELECT id FROM t WHERE d = '2020-01-01'`
- **THEN** 返回 `d` 等于该日期的行，不返回 `42804`

#### Scenario: 非法字面量

- **WHEN** 向 `DATE` 列插入 `'2020-13-01'`
- **THEN** 返回 `22007`

### Requirement: 声明类型与修饰符

`CREATE TABLE` 与 `ALTER TABLE ADD COLUMN` MUST 保留 PostgreSQL 声明类型与 `typmod`：
`SMALLINT`/`INTEGER`/`INT`/`INT4` 等整数别名映射到 `int2`/`int4`/`int8`，
`REAL`/`DOUBLE PRECISION`/`FLOAT(p)` 映射到 `float4`/`float8`，
`VARCHAR(n)`/`CHARACTER VARYING(n)` 映射到 `varchar` 且 `typmod = n + 4`，
`CHAR(n)`/`CHARACTER(n)` 映射到 `bpchar` 且 `typmod = n + 4`（省略长度时按 `character(1)`），
`NUMERIC(p,s)` 的 `typmod = ((p << 16) | s) + 4`，`TIMESTAMP(p)`/`TIME(p)` 的 `typmod = p`。
存储 MUST 继续使用规范类型，MUST NOT 因声明类型改变行编码或键编码。

#### Scenario: 长度修饰符被接受

- **WHEN** 执行 `CREATE TABLE t (a VARCHAR(20), b CHAR(5), c NUMERIC(10,2))`
- **THEN** 建表成功，三列分别记录 `varchar`/`bpchar`/`numeric` 与对应 typmod

#### Scenario: 省略长度

- **WHEN** 执行 `CREATE TABLE t (a VARCHAR, b CHAR)`
- **THEN** `a` 的 typmod 为 `-1`，`b` 按 `character(1)` 记录 typmod `5`

#### Scenario: 存储不受影响

- **WHEN** 向 `INTEGER` 列写入 `9223372036854775807`
- **THEN** 写入成功（存储仍是 8 字节规范类型），元数据仍显示 `integer`

### Requirement: 常用标量函数

服务器 SHALL 提供条件函数 `coalesce`/`greatest`/`least`、字符串函数（`length`、`octet_length`、
`upper`、`lower`、`substr`、`replace`、`trim` 系列、`concat`、`left`、`right`、`strpos`、
`repeat`、`reverse`、`lpad`、`rpad`）、数学函数（`abs`、`mod`、`sqrt`、`power`、`round`、
`floor`、`ceil`、`trunc`）、时间函数（`now`、`current_timestamp`、`current_date`、
`current_time`、`localtimestamp`）以及 `extract(field from value)`。
字符串函数在 `NULL` 输入时 MUST 返回 `NULL`（`concat` MUST 跳过 `NULL`）；
非文本参数 MUST 返回 `42804`；`sqrt` 负数 MUST 返回 `2201F`；除零 MUST 返回 `22012`。

#### Scenario: COALESCE 与 NULL

- **WHEN** 执行 `SELECT coalesce(NULL, NULL, 7)`
- **THEN** 返回 `7`

#### Scenario: 字符串与长度

- **WHEN** 执行 `SELECT length('héllo'), octet_length('héllo')`
- **THEN** 返回 `5` 与 `6`

#### Scenario: 数值舍入

- **WHEN** 执行 `SELECT round(2.5), round(-2.5), round(12.345, 2)`
- **THEN** 返回 `3`、`-3`、`12.35`

#### Scenario: extract

- **WHEN** 执行 `SELECT extract(year from CAST('2021-03-04 05:06:07' AS TIMESTAMP))`
- **THEN** 返回 `2021`

#### Scenario: 错误码

- **WHEN** 执行 `SELECT length(1)` 或 `SELECT sqrt(-1)`
- **THEN** 分别返回 `42804` 与 `2201F`

### Requirement: 运行期数组与集合返回函数

服务器 SHALL 支持 `array[...]` 构造器与运行期数组类型（元素为 text/bigint/boolean），
数组 MUST 以 PostgreSQL 文本格式（`{...}`）输出，且 MUST NOT 可存储为列类型。

`unnest(array)` 与 `generate_subscripts(array, 1)` 出现在 `SELECT` 列表时 MUST 展开为多行；
同一行有多个 SRF 时 MUST 按位置 zip，缺位补 `NULL`；输入空数组 MUST 产生 0 行；
其他非 SRF 表达式 MUST 在每一条展开行上重复。

#### Scenario: 展开数组

- **WHEN** 执行 `SELECT unnest(ARRAY[1, 2, 3])`
- **THEN** 返回三行 `1`、`2`、`3`

#### Scenario: 与其他列组合

- **WHEN** 执行 `SELECT id, unnest(ARRAY['x', 'y']) FROM t WHERE id = 1`
- **THEN** 返回两行，`id` 都为 `1`

#### Scenario: 空数组

- **WHEN** 执行 `SELECT unnest(ARRAY[])`
- **THEN** 返回 0 行

#### Scenario: 数组类型

- **WHEN** 对 `SELECT array_agg(name)` 执行 `Describe`
- **THEN** 列类型为 `text[]`（OID `1009`）

### Requirement: 数组聚合与量化比较

`array_agg(expr [ORDER BY key [DESC]])` SHALL 返回数组并 MUST 忽略 `NULL` 元素，排序 MUST 在
聚合内生效；`bool_and`/`bool_or` SHALL 忽略 `NULL`，全为 `NULL` 时返回 `NULL`。

`expr op ANY (array)` 与 `expr op ALL (array)` MUST 按三值逻辑求值：任一为真（ANY）或任一为假
（ALL）即可确定结果；否则若存在 `NULL` 元素返回 `NULL`，否则返回 `FALSE`/`TRUE`。

#### Scenario: 聚合排序

- **WHEN** 执行 `SELECT array_agg(name ORDER BY name DESC) FROM t`
- **THEN** 返回按名称降序的数组字面量

#### Scenario: ANY

- **WHEN** 执行 `SELECT id FROM t WHERE id = ANY (ARRAY[1, 3])`
- **THEN** 返回 `id` 为 1 或 3 的行

#### Scenario: 布尔聚合

- **WHEN** 执行 `SELECT bool_and(flag), bool_or(flag) FROM t`
- **THEN** 分别返回所有值都为真、任一值为真

### Requirement: SET 参数白名单

`SET` SHALL 只接受白名单参数：未知参数 MUST 返回 `42704`，已知但未实现 MUST 返回 `0A000`，
只读参数 MUST 返回 `55P02`，取值非法 MUST 返回 `22023`。`SET` MUST NOT 对任何参数返回成功
而无效果。`SHOW name` 与 `RESET name` MUST 经过同一校验，未知参数返回 `42704`。

#### Scenario: 未知参数

- **WHEN** 执行 `SET no_such_param = 1`
- **THEN** 返回 SQLSTATE `42704`，会话参数不变

#### Scenario: 非法取值

- **WHEN** 执行 `SET statement_timeout = 'soon'` 或 `SET synchronous_commit = 'maybe'`
- **THEN** 返回 SQLSTATE `22023`

#### Scenario: 未知参数查询与重置

- **WHEN** 依次执行 `SHOW no_such_param`、`RESET no_such_param`
- **THEN** 两条语句都返回 SQLSTATE `42704`

### Requirement: 可存储参数

以下参数 MUST 被接受并保存，且 `SHOW` 返回规范化后的值：
`application_name`、`client_encoding`（仅 UTF8）、`DateStyle`（仅 ISO）、
`TimeZone`（仅 UTC）、`extra_float_digits`（-15..3）、`standard_conforming_strings`（仅 `on`）、
`search_path`（仅 `main`/`public`）、`default_transaction_isolation`（仅 `read committed`）。

#### Scenario: 接受并存储

- **WHEN** 执行 `SET application_name = 'migrator'` 后 `SHOW application_name`
- **THEN** 返回 `migrator`；`RESET application_name` 后 `SHOW` 返回空串

#### Scenario: 受限制的取值

- **WHEN** 执行 `SET client_encoding = 'LATIN1'` 或 `SET search_path = 'other'`
- **THEN** 分别返回 SQLSTATE `0A000` 与 `3F000`，原值不变

### Requirement: 只读与不支持参数

只读参数（`server_version`、`server_version_num`、`server_encoding`、`integer_datetimes`、
`IntervalStyle`、`is_superuser`、`max_identifier_length`、`session_authorization`）
MUST 返回 `55P02`；已知但不支持的参数（`work_mem`、`shared_buffers`、`jit`、`enable_*`、
`lock_timeout` 等）MUST 返回 `0A000`，且 MUST NOT 记录该值。

#### Scenario: 未实现参数

- **WHEN** 执行 `SET work_mem = '4MB'`
- **THEN** 返回 SQLSTATE `0A000`，不记录该值

#### Scenario: 只读参数

- **WHEN** 执行 `SET server_version = '15.0'`
- **THEN** 返回 SQLSTATE `55P02`

### Requirement: SET 的作用域

`SET [SESSION] name = value` SHALL 影响当前会话直到被重置或会话结束。
`SET LOCAL name = value` MUST 只在当前事务内生效，`COMMIT`/`ROLLBACK`/事务被强制回滚后
MUST 恢复原值。没有活跃事务时执行 `SET LOCAL` MUST 返回 SQLSTATE `25P01`；
通过简单/扩展协议执行时服务器总是开启隐式事务，因此 `SET LOCAL` 在该语句批次结束时回滚。
事务内的 `SET` 在 `ROLLBACK` 后 MUST 恢复为事务开始前的值。

#### Scenario: SET LOCAL 只影响当前事务

- **WHEN** 会话值为 `app`，事务内执行 `SET LOCAL application_name = 'tmp'` 并查询，随后 `COMMIT`
- **THEN** 事务内 `SHOW application_name` 返回 `tmp`，提交后返回 `app`

#### Scenario: 事务回滚撤销 SET

- **WHEN** 事务内执行 `SET application_name = 'tmp'` 后 `ROLLBACK`
- **THEN** `SHOW application_name` 恢复为事务前的值

#### Scenario: 无事务时 SET LOCAL

- **WHEN** 嵌入式会话（无隐式事务）执行 `SET LOCAL application_name = 'tmp'`
- **THEN** 返回 SQLSTATE `25P01`，会话值不变

#### Scenario: 协议下 SET LOCAL 不泄漏

- **WHEN** 通过简单查询执行 `SET LOCAL application_name = 'tmp'`，随后在同一连接查询 `SHOW application_name`
- **THEN** 第二次查询返回该批次之前的会话值

#### Scenario: RESET ALL

- **WHEN** 修改若干参数后执行 `RESET ALL`
- **THEN** 所有参数恢复为默认值，`SHOW ALL` 只包含白名单参数

### Requirement: synchronous_commit 生效

`synchronous_commit = on|local|remote_write|remote_apply` 时，事务提交 MUST 在返回
`COMMIT`/`CommandComplete` 前完成持久化（fsync）；`off` 时 MUST NOT 在该事务提交时 fsync。
`off` 的可见性语义为：进程崩溃可能丢失最近提交的事务，但数据库 MUST 保持可恢复且无部分写入。

#### Scenario: off 跳过持久化调用

- **WHEN** `SET synchronous_commit = off` 后提交一条 `INSERT`
- **THEN** 引擎的持久化调用计数不增加

#### Scenario: on 触发持久化

- **WHEN** `SET synchronous_commit = on`（或默认）后提交一条 `INSERT`
- **THEN** 引擎的持久化调用计数增加

### Requirement: statement_timeout 生效

`statement_timeout` SHALL 接受非负整数毫秒，或带 `ms`/`s` 后缀的时长；`0` 表示不限制。
超过时限的语句 MUST 以 SQLSTATE `57014` 中断，且 MUST NOT 返回部分结果。
显式事务内超时后，事务 MUST 进入 aborted 状态，后续语句返回 `25P02`。

#### Scenario: 长扫描超时

- **WHEN** `SET statement_timeout = 1` 后执行需要扫描大量行的连接查询
- **THEN** 返回 SQLSTATE `57014`，不返回结果集

#### Scenario: 超时后事务中止

- **WHEN** 显式事务内语句因超时返回 `57014`
- **THEN** 后续语句返回 SQLSTATE `25P02`，`ROLLBACK` 可结束事务

#### Scenario: 0 表示不限制

- **WHEN** `SET statement_timeout = 0` 后执行同样的长查询
- **THEN** 语句正常完成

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

### Requirement: 声明类型的写入约束

写入（`INSERT`/`UPDATE`/`COPY` 等价路径）MUST 按列的声明类型校验：
`VARCHAR(n)` 与 `CHAR(n)` 的字符数超过 `n` MUST 返回 `22001`；
`CHAR(n)` 存入前 MUST 去掉尾随空格；
`SMALLINT` 超出 -32768..32767、`INTEGER` 超出 -2^31..2^31-1 MUST 返回 `22003`；
`REAL` 转换后溢出 f32 范围 MUST 返回 `22003`；`NUMERIC(p,s)` MUST 按半入舍入并在整数位
超限时返回 `22003`。读取旧数据 MUST NOT 因越界而失败。

#### Scenario: VARCHAR 超长

- **WHEN** 向 `VARCHAR(5)` 列写入 `'abcdef'`
- **THEN** 返回 SQLSTATE `22001`，行不写入

#### Scenario: 边界内可写

- **WHEN** 向 `VARCHAR(5)` 写入 `'abcde'`、向 `CHAR(3)` 写入 `'ab'`
- **THEN** 两条都成功；`CHAR(3)` 存储值为 `ab`

#### Scenario: SMALLINT 越界

- **WHEN** 向 `SMALLINT` 写入 `32768` 或 `-32769`
- **THEN** 返回 SQLSTATE `22003`

#### Scenario: 旧数据仍可读

- **WHEN** 表在启用约束前已存在超长 `VARCHAR(5)` 值
- **THEN** `SELECT` 仍能读出该值，只有再次写入或显式转换才校验

### Requirement: 显式 CAST 的截断与范围

显式 `CAST(expr AS type)` MUST 遵循 PostgreSQL：转 `VARCHAR(n)`/`CHAR(n)` 时截断到 `n`
个字符且不报错；转 `SMALLINT`/`INTEGER` 越界 MUST 返回 `22003`；转 `REAL` 溢出 MUST 返回
`22003`；转 `NUMERIC(p,s)` MUST 舍入并在整数位超限时返回 `22003`。

#### Scenario: CAST 截断

- **WHEN** 执行 `SELECT CAST('abcdef' AS VARCHAR(3))`
- **THEN** 返回 `abc`，无错误

#### Scenario: CAST 越界

- **WHEN** 执行 `SELECT CAST(40000 AS SMALLINT)`
- **THEN** 返回 SQLSTATE `22003`

#### Scenario: CAST 数值精度

- **WHEN** 执行 `SELECT CAST('1.239' AS NUMERIC(4,2))`
- **THEN** 返回 `1.24`；`CAST(1234.5 AS NUMERIC(4,1))` 返回 SQLSTATE `22003`

### Requirement: CHAR(n) 的行为

`CHAR(n)`（`bpchar`）MUST 在写入时拒绝超长值并去掉尾随空格；`length()` MUST 返回去掉
尾随空格后的长度；比较 MUST 按文本语义（尾随空格有意义）。显示时 MUST NOT 补空格。
这是相对 PostgreSQL 的已知偏离，记录在 `docs/compatibility.md`。

#### Scenario: 尾随空格

- **WHEN** 向 `CHAR(3)` 写入 `'a  '` 并执行 `SELECT c, length(c) FROM t`
- **THEN** 返回 `a` 与 `1`

#### Scenario: 与字面量比较

- **WHEN** `CHAR(3)` 列存入 `'ab'` 后执行 `WHERE c = 'ab'`
- **THEN** 命中该行

### Requirement: 语法选项必须实现或报错

解析器接受的每个有语义的选项 MUST 要么改变行为，要么返回明确 SQLSTATE，MUST NOT 被丢弃。
`REFRESH ... CONCURRENTLY`、`DECLARE ... BINARY CURSOR`、非默认 `COLLATE`、`EXPLAIN VERBOSE`、
`ANALYZE VERBOSE`、`CREATE SEQUENCE ... AS <type>`、`PREPARE name (types)` MUST 返回 `0A000`；
`DROP FUNCTION name(types)` 的签名 MAY 被忽略（无函数重载）。

无法支持的语法（`CREATE TABLE ... WITH (...)`、`CREATE UNLOGGED TABLE`、
`TRUNCATE ... RESTART IDENTITY`、`FOR UPDATE NOWAIT`、`SET TRANSACTION READ ONLY`）
MUST 返回 `42601`。

#### Scenario: 选项被丢弃

- **WHEN** 执行 `EXPLAIN VERBOSE SELECT 1` 或 `CREATE SEQUENCE s AS INTEGER`
- **THEN** 返回 SQLSTATE `0A000`，而不是静默成功

### Requirement: 启动参数必须校验

启动包中的 `options`、非 `false` 的 `replication`、非 UTF8 的 `client_encoding` MUST 在
握手阶段返回 `0A000`，且 MUST NOT 建立会话。

#### Scenario: 不支持的启动参数

- **WHEN** 客户端在启动包中发送 `options` 或 `replication=database`
- **THEN** 服务器返回 `0A000` 并关闭连接

#### Scenario: 非 UTF8 客户端编码

- **WHEN** 启动包声明 `client_encoding=LATIN1`
- **THEN** 服务器返回 `0A000`，不建立会话

#### Scenario: CONCURRENTLY

- **WHEN** 执行 `REFRESH MATERIALIZED VIEW CONCURRENTLY mv`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: BINARY 游标

- **WHEN** 执行 `DECLARE c BINARY CURSOR FOR SELECT 1`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: COLLATE

- **WHEN** 执行 `SELECT 1 COLLATE "de_DE"` 或在列定义中写非默认 `COLLATE`
- **THEN** 返回 SQLSTATE `0A000`；`COLLATE "C"`/`default` 可接受（与字节序行为一致）

#### Scenario: 序列类型与 PREPARE 类型列表

- **WHEN** 执行 `CREATE SEQUENCE s AS INTEGER` 或 `PREPARE p (INT) AS SELECT 1`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: 矩阵回归

- **WHEN** 运行 `scripts/check-silent` 与 `crates/dayudb/tests/silent_noop.rs`
- **THEN** 每个“接受但无效果”的入口都有断言；解析器新增丢弃选项会导致 CI 失败

### Requirement: SERIAL 列

`SMALLSERIAL`、`SERIAL`、`BIGSERIAL` MUST 分别声明为 `int2`、`int4`、`int8`，
并 MUST 在 `CREATE TABLE` 时创建同名序列 `<table>_<column>_seq`，把列默认值设为
`nextval('<seq>')` 且设为 `NOT NULL`。省略该列的 `INSERT` MUST 取得递增值。
`DROP TABLE` 与 `DROP COLUMN` MUST 删除该列拥有的序列。
列同时声明 `DEFAULT` 与 `SERIAL` MUST 返回 `42601`。

#### Scenario: 自增主键

- **WHEN** 执行 `CREATE TABLE t (id SERIAL PRIMARY KEY, name TEXT)` 并两次省略 `id` 插入
- **THEN** 两行 `id` 分别为 `1`、`2`

#### Scenario: 声明类型

- **WHEN** 分别使用 `SMALLSERIAL`/`SERIAL`/`BIGSERIAL` 建表
- **THEN** `format_type` 返回 `smallint`/`integer`/`bigint`

#### Scenario: 删除表级联序列

- **WHEN** 对含 `SERIAL` 列的表执行 `DROP TABLE`
- **THEN** 其序列一并删除，`nextval('<table>_<column>_seq')` 返回 `42P01`

### Requirement: IDENTITY 列

`GENERATED ALWAYS AS IDENTITY` MUST 拒绝显式插入与更新（`428C9`），
除非 `INSERT ... OVERRIDING SYSTEM VALUE`；`GENERATED BY DEFAULT AS IDENTITY`
MUST 接受显式值，`OVERRIDING USER VALUE` MUST 忽略显式值并改用序列。
可选的 `START WITH`/`INCREMENT BY` MUST 作用于底层序列；其他序列选项 MUST 返回 `0A000`。
`UPDATE` 对 `ALWAYS` 列只允许 `SET <col> = DEFAULT`。

#### Scenario: ALWAYS 拒绝显式值

- **WHEN** 向 `GENERATED ALWAYS AS IDENTITY` 列显式插入 `5`
- **THEN** 返回 SQLSTATE `428C9`，`DETAIL` 说明该列是 `GENERATED ALWAYS`

#### Scenario: OVERRIDING SYSTEM VALUE

- **WHEN** 使用 `INSERT ... OVERRIDING SYSTEM VALUE VALUES (5, ...)`
- **THEN** 插入成功，序列值不被消耗

#### Scenario: BY DEFAULT

- **WHEN** 使用 `GENERATED BY DEFAULT AS IDENTITY` 并显式插入 `10`
- **THEN** 插入 `10`；后续省略该列时使用序列值

#### Scenario: 序列选项

- **WHEN** 声明 `(START WITH 100 INCREMENT BY 5)`
- **THEN** 前两个自动值分别为 `100`、`105`

### Requirement: INSERT ... SELECT

`INSERT INTO t [(columns)] SELECT ...` MUST 执行源查询并按位置写入目标列。
源查询 MUST 在写入开始前物化，自引用时 MUST NOT 读到本次插入的行。
列数与目标列数不一致 MUST 返回 `42601`；类型不匹配 MUST 返回 `42804`
（或声明类型约束的 `22001`/`22003`）。
`ON CONFLICT`、`RETURNING` 与 identity 列规则 MUST 与 `INSERT ... VALUES` 一致；
源查询 MUST 受 SELECT 权限与行级安全策略约束。

#### Scenario: 基本复制

- **WHEN** 执行 `INSERT INTO dst (id, name) SELECT id, name FROM src`
- **THEN** 目标表得到源表的全部行，列按位置映射

#### Scenario: 列数不匹配

- **WHEN** 执行 `INSERT INTO t (a, b) SELECT x FROM src`
- **THEN** 返回 SQLSTATE `42601`，不写入任何行

#### Scenario: 自引用

- **WHEN** 对已有 2 行的表执行 `INSERT INTO t SELECT id + 100, name FROM t`
- **THEN** 只插入 2 行（源在写入前物化），不会递归膨胀

#### Scenario: identity 规则

- **WHEN** 向 `GENERATED ALWAYS AS IDENTITY` 列显式 SELECT 值写入
- **THEN** 返回 SQLSTATE `428C9`，除非使用 `OVERRIDING SYSTEM VALUE`

#### Scenario: 与 ON CONFLICT 组合

- **WHEN** 执行 `INSERT INTO t SELECT ... ON CONFLICT (id) DO NOTHING`
- **THEN** 冲突行被跳过，其余行写入

### Requirement: 非递归 CTE

`WITH name [(columns)] AS (query) [, ...] SELECT ...` MUST 可用；CTE MUST 能引用
同一 `WITH` 列表中更早定义的 CTE。列清单 MUST 按位置重命名结果列，数量不匹配
MUST 返回 `42601`。
`WITH RECURSIVE` 与 `AS MATERIALIZED` MUST 返回 `0A000`；`AS NOT MATERIALIZED` MAY 接受。
CTE 自引用且未声明 `RECURSIVE` MUST 返回 `42P01`。
CTE 每次被引用 MUST 重新执行（与 PostgreSQL 12+ 的内联语义一致）。

#### Scenario: 基本 CTE

- **WHEN** 执行 `WITH c AS (SELECT 1 AS x) SELECT * FROM c`
- **THEN** 返回一行 `1`

#### Scenario: 列别名

- **WHEN** 执行 `WITH c(a) AS (SELECT 2) SELECT a FROM c`
- **THEN** 返回 `2`；`WITH c(a, b) AS (SELECT 1)` 返回 `42601`

#### Scenario: 链式引用

- **WHEN** 执行 `WITH a AS (SELECT 1 AS x), b AS (SELECT x + 1 AS y FROM a) SELECT y FROM b`
- **THEN** 返回 `2`

#### Scenario: 多次引用

- **WHEN** 执行 `WITH c AS (SELECT 1 AS x) SELECT a.x, b.x FROM c a, c b`
- **THEN** 返回一行两列，均为 `1`

#### Scenario: 递归与物化

- **WHEN** 执行 `WITH RECURSIVE ...` 或 `WITH c AS MATERIALIZED (...)`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: 自引用

- **WHEN** 执行 `WITH c AS (SELECT * FROM c) SELECT * FROM c`
- **THEN** 返回 SQLSTATE `42P01`

### Requirement: BETWEEN 与 ILIKE 与拼接

`BETWEEN a AND b` MUST 等价于 `x >= a AND x <= b`（边界含等号），`NOT BETWEEN` MUST 取反；
`BETWEEN SYMMETRIC` MUST 对两个边界排序后比较。
`ILIKE`/`NOT ILIKE` MUST 在大小写折叠后按 LIKE 规则匹配。
`||` MUST 拼接两个文本值；任一操作数为 NULL 时结果 MUST 为 NULL；
任一操作数不是文本 MUST 返回 `42883`。
`LIKE`/`ILIKE` 的 `ESCAPE` 子句 MUST 返回 `0A000`。

#### Scenario: BETWEEN 边界

- **WHEN** 执行 `SELECT 10 BETWEEN 1 AND 10` 与 `SELECT 11 BETWEEN 1 AND 10`
- **THEN** 分别返回真与假

#### Scenario: SYMMETRIC

- **WHEN** 执行 `SELECT 5 BETWEEN SYMMETRIC 10 AND 1`
- **THEN** 返回真

#### Scenario: ILIKE

- **WHEN** 执行 `SELECT 'ABC' ILIKE 'abc'`
- **THEN** 返回真

#### Scenario: 拼接

- **WHEN** 执行 `SELECT 'a' || 'b'` 与 `SELECT ('a' || NULL) IS NULL`
- **THEN** 分别返回 `ab` 与真；`SELECT 1 || 2` 返回 `42883`

#### Scenario: ESCAPE

- **WHEN** 执行 `SELECT 'a%b' LIKE 'a\%b' ESCAPE '\'`
- **THEN** 返回 SQLSTATE `0A000`

### Requirement: 限定星号

`SELECT qualifier.*` 与 `RETURNING qualifier.*` MUST 只展开限定符匹配的列，
顺序与来源列一致。`qualifier` 可以是表名或别名。没有匹配列时 MUST 返回 `42P01`。
`SELECT t.*, t.id` MUST 允许重复列。

#### Scenario: 别名展开

- **WHEN** 执行 `SELECT x.* FROM t AS x`
- **THEN** 返回 `t` 的全部列

#### Scenario: 连接中的限定星号

- **WHEN** 执行 `SELECT a.*, b.y FROM a JOIN b ON a.id = b.id`
- **THEN** 先返回 `a` 的全部列，再返回 `b.y`

#### Scenario: 未知限定符

- **WHEN** 执行 `SELECT missing.* FROM t`
- **THEN** 返回 SQLSTATE `42P01`

#### Scenario: RETURNING

- **WHEN** 执行 `INSERT ... RETURNING t.*`
- **THEN** 返回插入行的全部列

### Requirement: 冻结构造与数组后缀必须报错

冻结清单中的构造 MUST 返回明确错误：窗口函数与递归 CTE 为 `0A000`，
`SERIALIZABLE` 为 `0A000`，依赖 `pg_dump` 的系统函数为 `42883`。
`INT[]` 等数组列类型 MUST 返回 `0A000`，MUST NOT 被静默忽略后缀后按标量继续执行。
表达式级下标/字段访问 MAY 保留解析（psql `\d` 的 `int2vector` 查询依赖）。

#### Scenario: 数组列

- **WHEN** 执行 `CREATE TABLE t (id BIGINT PRIMARY KEY, v INT[])`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: 冻结项

- **WHEN** 执行窗口函数、递归 CTE 或 `BEGIN ISOLATION LEVEL SERIALIZABLE`
- **THEN** 分别返回 SQLSTATE `0A000`

### Requirement: ALTER COLUMN TYPE

`ALTER TABLE t ALTER [COLUMN] c [SET DATA] TYPE <type>` MUST 重写该列全部值、
更新声明类型与 typmod、并重建该表的索引。
转换 MUST 使用显式 `CAST` 语义；不满足目标声明类型时 MUST 返回 `22001`/`22003`
且整个操作回滚。主键列 MUST 返回 `0A000`；`USING` 子句 MUST 返回 `0A000`。

#### Scenario: 类型放宽

- **WHEN** 把 `INTEGER` 列改为 `BIGINT`
- **THEN** 原有值保留，`format_type` 返回 `bigint`，索引重建后可继续保证唯一性

#### Scenario: 收窄失败回滚

- **WHEN** 列中有 `'abcd'` 时执行 `ALTER COLUMN v TYPE VARCHAR(3)`
- **THEN** 返回 SQLSTATE `22001`，列类型与数据保持不变

#### Scenario: 主键与 USING

- **WHEN** 修改主键列类型，或使用 `USING` 表达式
- **THEN** 返回 SQLSTATE `0A000`

### Requirement: 栈深度与数值溢出必须报错

查询、函数或 JSON 的嵌套超过实现上限时 MUST 返回 `54001`，MUST NOT 因栈溢出终止进程。
`BIGINT` 取负越界 MUST 返回 `22003`；`INTERVAL` 字面量数值溢出 MUST 返回 `22007`。

#### Scenario: 递归 SQL 函数

- **WHEN** 调用 `SELECT infinite_recurse()`（函数体再次调用自身）
- **THEN** 返回 `54001`，消息为 `stack depth limit exceeded`，服务器仍可用

#### Scenario: 深层 JSON

- **WHEN** 解析嵌套 2000 层的 JSON 文本
- **THEN** 返回 `54001`，进程不崩溃

#### Scenario: 深层括号

- **WHEN** 执行含 2000 层括号的表达式
- **THEN** 返回 `54001`

#### Scenario: 数值溢出

- **WHEN** 计算 `-(-9223372036854775808)` 或超范围 interval
- **THEN** 分别返回 `22003` / `22007`

### Requirement: 类型字面量

`type 'literal'` MUST 按显式 CAST 语义解析，支持 `bool`、`int2`、`int4`、`int8`、
`float4`、`float8`、`numeric`、`text`、`varchar`、`char`、`uuid`、`jsonb`、
`date`、`time`、`timestamp`、`timestamptz`、`interval`、`bytea`。
带修饰符（如 `varchar(3) 'abcdef'`）MUST 使用 CAST 的截断/范围规则。
`numeric '1.50'` MUST 保留字面量的 scale。

#### Scenario: 布尔与整数

- **WHEN** 执行 `SELECT bool 't'`、`SELECT int2 '12'`、`SELECT int8 '12'`
- **THEN** 分别返回 `t`、`12`、`12`

#### Scenario: 越界

- **WHEN** 执行 `SELECT int2 '100000'`
- **THEN** 返回 SQLSTATE `22003`

#### Scenario: 带修饰符

- **WHEN** 执行 `SELECT varchar(3) 'abcdef'`
- **THEN** 返回 `abc`

### Requirement: EXPLAIN 选项

`EXPLAIN` MUST 接受括号选项：`ANALYZE`、`COSTS`（含 on/off）、`FORMAT TEXT`、
以及仅影响细节的 `BUFFERS`/`TIMING`/`SUMMARY`/`SETTINGS`/`WAL`。
`COSTS OFF` MUST 从计划行中省略 `rows`/`cost`。`VERBOSE` MUST 返回 `0A000`。
`getdatabaseencoding()` MUST 返回 `UTF8`。`UNLOGGED TABLE` MUST 按普通表创建。

#### Scenario: COSTS OFF

- **WHEN** 执行 `EXPLAIN (COSTS OFF) SELECT 1`
- **THEN** 输出包含 `Project` 且不含 `cost=`

#### Scenario: 未知选项

- **WHEN** 执行 `EXPLAIN (NONSENSE) SELECT 1`
- **THEN** 返回 SQLSTATE `0A000`

### Requirement: 别名列清单与真值判断

`FROM t AS x(a, b)`、`FROM (query) AS x(a, b)`、`FROM f(...) AS x(a, b)` MUST 按位置
重命名结果列；数量不匹配 MUST 返回 `42601`。
`IS TRUE`/`IS FALSE`/`IS NOT TRUE`/`IS NOT FALSE`/`IS UNKNOWN` MUST 按三值逻辑求值
（`NULL IS TRUE` 为假，`NULL IS NOT TRUE` 为真）。

#### Scenario: 派生表列别名

- **WHEN** 执行 `SELECT id FROM (VALUES (1)) AS t(id)`
- **THEN** 输出列名为 `id`

#### Scenario: 数量不匹配

- **WHEN** 执行 `SELECT * FROM (SELECT 1) AS t(a, b)`
- **THEN** 返回 SQLSTATE `42601`

#### Scenario: IS TRUE

- **WHEN** 执行 `SELECT NULL IS TRUE` 与 `SELECT NULL IS NOT TRUE`
- **THEN** 分别返回假与真

### Requirement: 进制字面量与输入校验

整数字面量与字符串到整数的转换 MUST 接受 `0b`/`0o`/`0x` 前缀；
`pg_input_is_valid(text, type)` MUST 返回该文本能否转换为指定类型。
`VACUUM` MUST 被接受并作为空操作；`CREATE TABLE ... INHERITS` MUST 返回 `0A000`。

#### Scenario: 进制

- **WHEN** 执行 `SELECT int2 '0b100101'`、`SELECT 0o17`、`SELECT 0x1f`
- **THEN** 分别返回 37、15、31

#### Scenario: 输入校验

- **WHEN** 执行 `SELECT pg_input_is_valid('100000', 'int2')`
- **THEN** 返回假

#### Scenario: VACUUM

- **WHEN** 执行 `VACUUM (ANALYZE) t`
- **THEN** 返回成功（空操作）

### Requirement: 服务端文件 COPY 与物理对象空操作

`COPY t [(cols)] FROM|TO '<path>' [WITH (...)]` MUST 支持文本格式，识别
`DELIMITER`、`NULL`、`HEADER`、`FORMAT text`；仅超级用户可执行；文件打不开 MUST 返回 `58P01`。
`CREATE/DROP TABLESPACE`、建表/索引的 `TABLESPACE` 子句、`ALTER TABLE ... SET/RESET (...)`、
`SET TABLESPACE`、`CLUSTER ON` MUST 被接受并作为空操作。
`CREATE TEMP TABLE` MUST 被接受（按普通表处理）。
`GRANT/REVOKE ... ON SCHEMA` 与 `ON ALL TABLES IN SCHEMA` MUST 在单 schema 下被接受
（空操作）。

#### Scenario: COPY FROM 文件

- **WHEN** 执行 `COPY t FROM '/tmp/data.tsv'` 且文件为制表符分隔的文本
- **THEN** 行被写入，`\N` 解析为 NULL；非超级用户返回 `42501`

#### Scenario: COPY TO 文件

- **WHEN** 执行 `COPY t TO '/tmp/out.tsv'`
- **THEN** 文件按文本格式写出，NULL 写成 `\N`

#### Scenario: 物理对象语句

- **WHEN** 依次执行 `CREATE TABLESPACE ts LOCATION ''`、建表 `TABLESPACE ts`、
  `ALTER TABLE t SET (fillfactor=70)`、`DROP TABLESPACE ts`
- **THEN** 全部成功（空操作）

#### Scenario: TEMP 与 schema 授权

- **WHEN** 执行 `CREATE TEMP TABLE tt (id BIGINT PRIMARY KEY)` 与
  `GRANT SELECT ON ALL TABLES IN SCHEMA public TO public`
- **THEN** 语句成功

### Requirement: 无主键表与隐藏 rowid

`CREATE TABLE` MUST 允许省略 `PRIMARY KEY`。无主键表的行 MUST 由隐藏的单调 `rowid`
标识；`SELECT *`、`t.*`、`RETURNING *` MUST NOT 暴露该 rowid。
无主键表的 `INSERT` MUST 分配新 rowid；`UPDATE`/`DELETE` MUST 按行键定位且行键不变。
`CREATE UNIQUE INDEX`、部分索引与 `ON CONFLICT` MUST 正常工作。
`TRUNCATE` MUST 重置 rowid 计数器；`DROP TABLE` MUST 删除计数器。
分区表无主键 MUST 返回 `0A000`；`ctid` 查询 MUST 返回明确错误（当前为列不存在）。
并发插入同一无主键表 MUST 产生唯一 rowid。

#### Scenario: 建表与增删改查

- **WHEN** 执行 `CREATE TABLE logs (at TEXT, msg TEXT)`，插入 3 行，更新 1 行，删除 1 行
- **THEN** 语句全部成功；`SELECT *` 只返回 `at`/`msg` 两列

#### Scenario: 唯一索引

- **WHEN** 无主键表上创建唯一索引并插入重复值
- **THEN** 返回 SQLSTATE `23505`

#### Scenario: TRUNCATE 与重建

- **WHEN** `TRUNCATE` 后重新插入，或 `DROP TABLE` 后重建同名表
- **THEN** 新行正常插入，计数从 0 重新开始

#### Scenario: 分区限制

- **WHEN** 执行 `CREATE TABLE p (id BIGINT) PARTITION BY RANGE (id)`
- **THEN** 返回 SQLSTATE `0A000`

#### Scenario: 并发

- **WHEN** 4 个连接同时向同一无主键表插入
- **THEN** 全部成功，行数与插入次数一致，无重复 rowid

### Requirement: CREATE TABLE AS

`CREATE TABLE [IF NOT EXISTS] name AS SELECT ...` MUST 按查询结果列建表，
并用查询行填充；列类型/声明类型来自查询投影。目标表 MUST 为无主键表（rowid）。
`IF NOT EXISTS` 且表已存在时 MUST 为空操作。源查询 MUST 受 SELECT 权限/RLS 约束。

#### Scenario: 复制查询结果

- **WHEN** 执行 `CREATE TABLE dst AS SELECT id, name FROM src`
- **THEN** `dst` 拥有与查询相同的列与行，`SELECT *` 列数为 2

#### Scenario: IF NOT EXISTS

- **WHEN** 目标表已存在并执行 `CREATE TABLE IF NOT EXISTS dst AS SELECT 1`
- **THEN** 语句成功且已有数据不变

### Requirement: 文本字面量的隐式转换与 varchar 空格

`INSERT`/`UPDATE` 中 `TEXT` 字面量赋给 `BIGINT`/`DOUBLE`/`NUMERIC` 列 MUST 按目标类型解析
（失败 `22P02`，越界 `22003`）。
`VARCHAR(n)`/`CHAR(n)` 输入超长但超出部分全为空格时 MUST 截断；否则 MUST 返回 `22001`。
一元 `+` MUST 被接受。

#### Scenario: 文本转数值

- **WHEN** 执行 `INSERT INTO t (n) VALUES (' 123 ')`（`n BIGINT`）
- **THEN** 写入 `123`

#### Scenario: varchar 尾随空格

- **WHEN** 向 `VARCHAR(4)` 写入 `'abcd    '`
- **THEN** 存储值为 `abcd`

#### Scenario: 一元加号

- **WHEN** 执行 `SELECT +1`
- **THEN** 返回 `1`

### Requirement: 无主键表的备份、重放与冲突处理

无主键表的物理快照与 CDC 重放 MUST 保留 rowid 计数器，重放后继续插入
MUST NOT 覆盖已有行。逻辑 dump/restore MAY 重新分配 rowid，但 MUST NOT
与已恢复行冲突。`ON CONFLICT` MUST 支持基于唯一索引的 `DO NOTHING`/`DO UPDATE`。
`MERGE` MUST 支持无主键目标表（按 `ON` 条件全表匹配；多条匹配 `21000`）。
触发器与视图 MUST 能正常读写无主键表；`EXPLAIN`、`SELECT *`、`t.*`、
`RETURNING *` MUST NOT 暴露 rowid。

#### Scenario: 逻辑 dump 恢复后继续插入

- **WHEN** dump 一个含 3 行的无主键表并在空库 restore，再插入第 4 行
- **THEN** 共 4 行；重复插入唯一索引值返回 `23505`，不会覆盖已恢复行

#### Scenario: 物理快照与 CDC 重放

- **WHEN** 从快照恢复后重放无主键表的变更，再插入新行
- **THEN** 行数与内容正确，新 rowid 不与重放行冲突

#### Scenario: ON CONFLICT

- **WHEN** 无主键表有唯一索引，插入重复值并指定 `ON CONFLICT (v) DO UPDATE`
- **THEN** 更新已有行，行数不变；`DO NOTHING` 时 `affected = 0`

#### Scenario: MERGE

- **WHEN** 对无主键目标表执行 `MERGE`，源行分别匹配/不匹配
- **THEN** 匹配行更新、未匹配行插入，结果行数正确

#### Scenario: 辅助路径不泄漏 rowid

- **WHEN** 在无主键表上创建触发器与视图，并执行 `EXPLAIN SELECT *`
- **THEN** 触发器看到 `NEW` 行；视图与 `EXPLAIN` 输出不含 rowid

### Requirement: 无主键分区表与父表 DML

`CREATE TABLE ... PARTITION BY RANGE/LIST` MUST 允许省略 `PRIMARY KEY`。
父表 MUST NOT 存储行；`INSERT` MUST 按分区键路由到子表，并由子表分配 rowid。
父表 `SELECT` MUST 合并所有子表行并携带真实行键（供 `FOR UPDATE` 使用）。
父表 `UPDATE`/`DELETE` MUST 遍历每个子表执行并汇总 `affected` 与 `RETURNING`。
父表 `COPY TO/FROM` 与 `TRUNCATE` MUST 覆盖全部子表。
父表上的 `CREATE INDEX`、`MERGE`、`ON CONFLICT` MUST 返回 `0A000`，
要求用户在具体子表上操作。

#### Scenario: 无主键范围分区

- **WHEN** 创建无主键父表并按 `RANGE (v)` 建两个子分区，向父表插入 3 行
- **THEN** 父表可读到 3 行，子表各含自己的行，`SELECT *` 不暴露 rowid

#### Scenario: 父表 UPDATE/DELETE

- **WHEN** 对无主键父表执行 `UPDATE ... WHERE` 与 `DELETE ... WHERE`
- **THEN** 命中行分布在哪个子表就被更新/删除，`affected` 正确

#### Scenario: 父表锁行

- **WHEN** 事务 A 对父表执行 `SELECT ... FOR UPDATE`，事务 B 执行 `NOWAIT`
- **THEN** 事务 B 返回 `55P03`，说明锁落在子表行键上

#### Scenario: 父表 COPY

- **WHEN** 对无主键父表执行 `COPY TO` 后 `TRUNCATE`，再 `COPY FROM`
- **THEN** 导出/导入覆盖全部子表，行数与分区分布不变

#### Scenario: 显式拒绝

- **WHEN** 在分区父表上执行 `CREATE INDEX`、`MERGE` 或 `ON CONFLICT`
- **THEN** 返回 `0A000`，不产生静默无操作

### Requirement: SQL 函数体 RETURN 写法

`CREATE [OR REPLACE] FUNCTION ... RETURNS ... [选项] RETURN expression` MUST 被接受，
并等价于 `AS 'SELECT expression'`。MUST 接受以下无执行语义的选项：
`PARALLEL {SAFE|UNSAFE|RESTRICTED}`、`[NOT] LEAKPROOF`、`COST n`、`ROWS n`、`WINDOW`。
函数重载仍 MUST 返回 `42723`（同名函数已存在）。

#### Scenario: RETURN 函数体

- **WHEN** 执行 `CREATE FUNCTION add1(n BIGINT) RETURNS BIGINT
  LANGUAGE SQL IMMUTABLE STRICT PARALLEL SAFE LEAKPROOF RETURN n + 1`
- **THEN** 创建成功，`SELECT add1(41)` 返回 `42`

#### Scenario: 同名函数

- **WHEN** 再次创建同名但参数类型不同的函数
- **THEN** 返回 `42723`，不静默覆盖

### Requirement: 嵌套块注释与 POSITION 语法

词法分析 MUST 支持 `/* ... /* ... */ ... */` 嵌套块注释。
`POSITION(needle IN haystack)` MUST 与 `position(haystack, needle)` 等价。

#### Scenario: 嵌套注释

- **WHEN** 执行 `SELECT /* outer /* inner */ still outer */ 1`
- **THEN** 返回 `1`

#### Scenario: POSITION

- **WHEN** 执行 `SELECT position('bc' IN 'abcd')`
- **THEN** 返回 `2`

### Requirement: DELETE 别名

`DELETE FROM table [AS] alias` MUST 使用别名解析过滤条件。
指定别名后引用原表名 MUST 返回 `42P01`，并给出指向别名的 HINT。

#### Scenario: 别名删除

- **WHEN** 执行 `DELETE FROM t AS d WHERE d.id = 2`
- **THEN** 删除对应行；`DELETE FROM t d WHERE t.id = 1` 返回 `42P01`

### Requirement: 布尔输入、布尔函数与文本转换

布尔文本输入 MUST 接受 `true/t/tr/tru`、`false/f/fa/fal/fals`、`yes/y/ye`、`no/n`、
`on`、`of/off`、`1/0`，忽略大小写与首尾空格；其他值 `22P02`。
整数显式转布尔时 `0` 为 false、非 0 为 true。
`booleq(a,b)`/`boolne(a,b)` MUST 返回布尔比较结果。
`boolean::text` MUST 输出 `true`/`false`。

#### Scenario: 布尔输入

- **WHEN** 执行 `SELECT bool 'yes'`、`SELECT bool 'off'`、`SELECT bool '   true   '`
- **THEN** 分别返回 `t`、`f`、`t`

#### Scenario: 布尔函数与转换

- **WHEN** 执行 `SELECT booleq(true, false)` 与 `SELECT true::text`
- **THEN** 返回 `f` 与 `true`

### Requirement: 文本拼接与表达式列名

`TEXT || 非文本` 与 `非文本 || TEXT` MUST 把非文本侧按文本输出（布尔用 `true`/`false`）；
两侧皆非文本仍 `42883`。未显式起别名时，函数表达式的输出列名 MUST 为函数名。

#### Scenario: 拼接

- **WHEN** 执行 `SELECT 'v: ' || 42` 与 `SELECT 'a' || true`
- **THEN** 返回 `v: 42` 与 `atrue`；`SELECT 1 || 2` 返回 `42883`

#### Scenario: 函数列名

- **WHEN** 执行 `SELECT char_length('abc')`
- **THEN** 结果列名为 `char_length`

### Requirement: 文本函数与拼接优先级

`||` MUST 低于 `+`/`-`、高于比较运算。
`concat_ws(sep, ...)` MUST 忽略 NULL 参数并用分隔符连接；`sep` 为 NULL 时返回 NULL。
`quote_literal(text)` MUST 用单引号包裹并转义；包含反斜杠时使用 `E'...'`。
`to_date(text, 'YYYYMMDD'|'YYYY-MM-DD')` MUST 返回 DATE。
`format()` MUST 支持 `%s`、`%I`、`%L`、`%%` 与 `%n$...`；参数不足/非法格式 `22023`。

#### Scenario: 拼接优先级

- **WHEN** 执行 `SELECT 'four: ' || 2 + 2`
- **THEN** 返回 `four: 4`

#### Scenario: concat_ws

- **WHEN** 执行 `SELECT concat_ws('#', 1, 2, NULL, 3)`
- **THEN** 返回 `1#2#3`；分隔符为 NULL 时返回 NULL

#### Scenario: format

- **WHEN** 执行 `SELECT format('INSERT INTO %I VALUES(%L,%L)', 'mytab', 10, 'Hello')`
- **THEN** 返回 `INSERT INTO mytab VALUES('10','Hello')`

### Requirement: generate_series、空值计数与大小函数

`generate_series(start, stop[, step])` MUST 作为表达式 SRF 按行返回整数；
`step = 0` MUST 返回 `22023`；结果超过 100 万行 MUST 返回 `54000`。
`num_nulls(...)`/`num_nonnulls(...)` MUST 统计参数中的 NULL/非 NULL 个数。
`pg_size_bytes(text)` MUST 解析 bytes/B/kB/MB/GB/TB/PB（大小写不敏感）；
`pg_size_pretty(bigint|numeric)` MUST 按 PG 单位输出。
超出 `i64` 的整数字面量 MUST 按 `NUMERIC` 解析。

#### Scenario: generate_series

- **WHEN** 执行 `SELECT generate_series(1, 3)` 与 `SELECT generate_series(1, 5, 2)`
- **THEN** 分别返回 `1,2,3` 与 `1,3,5`

#### Scenario: 空值计数

- **WHEN** 执行 `SELECT num_nulls(1, NULL, NULL)` 与 `num_nonnulls(1, NULL, 2)`
- **THEN** 返回 `2` 与 `2`

#### Scenario: 大小函数

- **WHEN** 执行 `SELECT pg_size_bytes('1kB')` 与 `SELECT pg_size_pretty(1000000::bigint)`
- **THEN** 返回 `1024` 与 `977 kB`

#### Scenario: 超大整数与最小 bigint

- **WHEN** 执行 `SELECT 11528652096115048447` 与 `SELECT '-9223372036854775808'::bigint`
- **THEN** 前者按 `NUMERIC` 返回，后者返回最小 bigint

### Requirement: FROM 表函数与嵌套 SRF

`FROM generate_series(start, stop[, step])` MUST 按值返回单列行，列名 MUST 为别名或函数名。
`FROM unnest(array)` MUST 逐元素返回行。未知表函数 MUST 返回 `42883`。
投影中的 SRF 参数 MUST 递归展开；多个 SRF 参数按位置 zip，标量参数广播。
`FROM` 中嵌套 SRF MUST 返回 `0A000`。

#### Scenario: FROM generate_series

- **WHEN** 执行 `SELECT * FROM generate_series(1, 3)`
- **THEN** 返回 3 行，值为 `1`、`2`、`3`

#### Scenario: 嵌套 SRF 参数

- **WHEN** 执行 `SELECT generate_series(1, generate_series(1, 3))`
- **THEN** 返回 6 行：`1,1,2,1,2,3`

#### Scenario: FROM 内嵌套 SRF

- **WHEN** 执行 `SELECT * FROM generate_series(1, generate_series(1, 3))`
- **THEN** 返回 `0A000` 与 `set-returning functions must appear at top level of FROM`

### Requirement: VARIADIC 数组参数

函数调用中的 `VARIADIC array_expr` MUST 在求值前展开为普通参数；
数组成员 MUST 按原顺序传入；NULL 数组 MUST 展开为零个参数。
`FROM` 表函数的 `VARIADIC` 参数 MUST 返回 `0A000`。

#### Scenario: format 与 concat

- **WHEN** 执行 `SELECT format('%s, %s', VARIADIC array['Hello', 'World'])`
- **THEN** 返回 `Hello, World`
- **WHEN** 执行 `SELECT concat(VARIADIC array[1, 2, 3])`
- **THEN** 返回 `123`

#### Scenario: NULL 数组

- **WHEN** 执行 `SELECT concat_ws(',', VARIADIC NULL::int[])`
- **THEN** 返回空字符串（零个参数）

### Requirement: string_agg 聚合

`string_agg(value, delimiter)` MUST 按分组拼接非 NULL 值；行间使用该行的 delimiter；
全为 NULL 时 MUST 返回 NULL。聚合内 `ORDER BY` MUST 生效。

#### Scenario: 分组拼接

- **WHEN** 执行 `SELECT g, string_agg(v, ',') FROM t GROUP BY g`
- **THEN** 每组内非空值按行顺序用 `,` 拼接

#### Scenario: 忽略 NULL

- **WHEN** 组内值为 `x`、NULL、`y`
- **THEN** 结果为 `x,y`，不会出现连续分隔符

### Requirement: format 宽度、精度与嵌套聚合

`format` MUST 支持 `%[n$][-0][width][.precision]s|I|L`；宽度/精度为 `*` 时 MUST
从参数读取；NULL 宽度/精度 MUST 按无宽度处理；负宽度 MUST 左对齐。
聚合函数 MUST 能作为标量函数参数参与聚合收集与求值，包括 `VARIADIC` 内的聚合。

#### Scenario: 宽度与对齐

- **WHEN** 执行 `SELECT format('>>%10s<<', 'Hello')` 与 `SELECT format('>>%-10s<<', 'Hello')`
- **THEN** 返回 `>>     Hello<<` 与 `>>Hello     <<`

#### Scenario: 参数宽度

- **WHEN** 执行 `SELECT format('>>%2$*1$L<<', 10, 'Hello')`
- **THEN** 返回 `>>   'Hello'<<`

#### Scenario: 聚合嵌套

- **WHEN** 执行 `SELECT format(string_agg('%s', ','), VARIADIC array_agg(v)) FROM t`
- **THEN** 每个非 NULL 值被格式化并用逗号连接

### Requirement: 数组 CAST

显式 CAST 到带 `[]` 后缀的类型 MUST 保留文本数组表示，不按元素类型解析；
`'{}'::int[]` MUST 得到空数组文本，`'{1,2}'::int[]` MUST 可用于 `VARIADIC`/`unnest`。
数组仍未列类型；数组运算符仍按未支持处理。

#### Scenario: 空数组 CAST

- **WHEN** 执行 `SELECT '{}'::int[]`
- **THEN** 返回 `{}`；`concat(VARIADIC '{}'::int[]) = ''` 为 true

#### Scenario: 非空数组 CAST

- **WHEN** 执行 `SELECT concat(VARIADIC '{1,2}'::int[])`
- **THEN** 返回 `12`

### Requirement: pg_input_error_info 表函数

`pg_input_error_info(text, type)` MUST 作为表函数返回一行四列
`message`、`detail`、`hint`、`sql_error_code`；输入可转换时 MUST 返回 0 行；
未知类型 MUST 返回 0 行。错误消息/错误码 MUST 与普通写入校验一致。

#### Scenario: 非法布尔输入

- **WHEN** 执行 `SELECT * FROM pg_input_error_info('junk', 'bool')`
- **THEN** 返回一行，`message` 为 `invalid input syntax for type boolean: "junk"`，
  `sql_error_code` 为 `22P02`

#### Scenario: 合法输入

- **WHEN** 执行 `SELECT * FROM pg_input_error_info('true', 'bool')`
- **THEN** 返回 0 行

### Requirement: 大小函数与 PG 单位边界

`pg_size_pretty` MUST 使用 PG 的 `10×1024` 单位边界与半数舍入；`numeric` 输入 MUST
保留整数精度（不能因 f64 丢位）。`pg_size_bytes` MUST 支持 bytes/B/kB/MB/GB/TB/PB，
大小写不敏感；非法单位 MUST 在 DETAIL 中保留原文并给出 HINT；超出 bigint 表示范围
MUST 返回 `22003`。

#### Scenario: 单位边界

- **WHEN** 执行 `pg_size_pretty(10485247::bigint)` 与 `pg_size_pretty(10485248::bigint)`
- **THEN** 返回 `10239 kB` 与 `10 MB`

#### Scenario: numeric 大值

- **WHEN** 执行 `pg_size_pretty(11528652096115048447)`
- **THEN** 返回 `10239 PB`，不因浮点转换丢失末位

#### Scenario: 非法单位

- **WHEN** 执行 `pg_size_bytes('1 AB')`
- **THEN** 返回 `22023`，DETAIL 为 `Invalid size unit: "AB".`，HINT 列出合法单位

### Requirement: CTAS 列名列表

`CREATE TABLE name (col1, col2, ...) AS <query>` MUST 用给定列名重命名查询投影；
列名数量与查询列数不一致 MUST 返回 `42601`；普通列定义语法 MUST 不受影响。

#### Scenario: 列名列表

- **WHEN** 执行 `CREATE TABLE ctv (v, h, i) AS VALUES ('a','x',1), ('b','y',2)`
- **THEN** 表列为 `v`/`h`/`i`，两行数据

#### Scenario: 数量不匹配

- **WHEN** 执行 `CREATE TABLE bad (a, b) AS SELECT 1`
- **THEN** 返回 `42601`

### Requirement: 角色选项与 SESSION AUTHORIZATION

角色 MUST 持久化 `superuser`、`login`、`createrole`、`createdb`；旧版角色记录 MUST
向后解码（缺失字段按 false）。`CREATE/ALTER ROLE` MUST 接受 REPLICATION/BYPASSRLS 等
选项（可无执行语义）。`CREATEROLE` 用户 MUST 可执行角色 DDL。
`SET SESSION AUTHORIZATION role|DEFAULT` MUST 切换当前会话用户；未知角色 MUST `42704`。

#### Scenario: 角色 DDL

- **WHEN** 执行 `CREATE ROLE r REPLICATION BYPASSRLS CREATEDB LOGIN` 与 `ALTER ROLE r SUPERUSER`
- **THEN** 角色存在且可登录；`SET SESSION AUTHORIZATION r` 后 `current_user()` 为 `r`

#### Scenario: CREATEROLE 权限

- **WHEN** 当前用户只有 `CREATEROLE` 而没有 `SUPERUSER`
- **THEN** 仍可创建、修改、删除角色

#### Scenario: 未知角色

- **WHEN** 执行 `SET SESSION AUTHORIZATION missing_role`
- **THEN** 返回 `42704`

### Requirement: 会话关键字与注释描述

`current_user`、`session_user`、`user`、`current_role`、`current_schema`、
`current_database`、`current_catalog` MUST 支持无括号写法。
`shobj_description`/`obj_description`/`col_description` MUST 可调用并返回 NULL（无注释存储）。

#### Scenario: 无括号 current_user

- **WHEN** 执行 `SELECT current_user`
- **THEN** 返回当前会话用户

#### Scenario: 注释描述

- **WHEN** 执行 `SELECT shobj_description(1, 'pg_authid') IS NULL`
- **THEN** 返回 true

### Requirement: GROUP 映射为 ROLE

`CREATE GROUP name` MUST 创建无 LOGIN 的角色；`DROP GROUP name` MUST 删除角色；
`GRANT/REVOKE ... TO/FROM GROUP name` MUST 按该角色处理。

#### Scenario: 创建组并授权

- **WHEN** 执行 `CREATE GROUP g`、`GRANT SELECT ON t TO GROUP g`、`DROP GROUP g`
- **THEN** 三条语句均成功

### Requirement: 注释与数据库权限

`COMMENT ON <kind> <name> IS <string>|NULL` MUST 持久化/删除注释；空串等同 NULL。
`shobj_description`/`obj_description`/`col_description` MUST 读取对应注释。
`GRANT ... ON DATABASE/SCHEMA` MUST 被接受（空操作）。`CREATE/DROP DATABASE` MUST
在无 CREATEDB 且非超级用户时返回 `42501`，否则为空操作。
`ALTER ROLE ... RENAME TO` MUST 迁移角色。

#### Scenario: 角色注释

- **WHEN** 执行 `COMMENT ON ROLE r IS 'hello'` 后查询 `shobj_description('r'::regrole,'pg_authid')`
- **THEN** 返回 `hello`；`COMMENT ... IS NULL` 后返回 NULL

#### Scenario: 数据库权限

- **WHEN** 无 CREATEDB 的角色执行 `CREATE DATABASE db`
- **THEN** 返回 `42501`；超级用户/CREATEDB 角色执行成功（空操作）

### Requirement: to_char 日期时间子集与 MAINTAIN

`to_char` MUST 支持 `YYYY`、`YY`、`MM`、`Mon`、`Month`、`DD`、`Dy`、`Day`、`HH24`、
`HH12`、`MI`、`SS`、`MS`、`US`、`AM`/`PM`、`Q`、`TZ` 等日期时间模式。
`GRANT/REVOKE ... MAINTAIN` MUST 被接受（暂不持久化）。
`ALTER ROLE` MUST 接受 CONNECTION LIMIT/VALID UNTIL/IN ROLE/ROLE/ADMIN；
`RESET SESSION AUTHORIZATION` MUST 恢复默认会话用户。

#### Scenario: 日期格式化

- **WHEN** 执行 `SELECT to_char(date '2014-12-15', 'Mon')`
- **THEN** 返回 `Dec`

#### Scenario: MAINTAIN

- **WHEN** 执行 `GRANT MAINTAIN ON t TO r`
- **THEN** 语句成功（不持久化）

### Requirement: 求值错误位置与 PG 类型名

函数调用与 `||` 的求值错误 MUST 携带源码字节位置；服务端 MUST 输出 `LINE/caret`。
`length` 非文本参数 MUST 返回 `42883` 与 `function length(integer) does not exist`；
`||` 两侧皆非文本 MUST 返回 `42883`，类型名使用 `integer`/`numeric` 等 PG 名称并带 HINT。
`right(text, n)` 为负时 MUST 跳过前 `|n|` 个字符。

#### Scenario: length 位置

- **WHEN** 执行 `SELECT length(42)`
- **THEN** 错误位置指向 `length`，消息与 HINT 与 PG 一致

#### Scenario: 拼接错误

- **WHEN** 执行 `SELECT 3 || 4.0`
- **THEN** 返回 `operator does not exist: integer || numeric`，位置指向 `||`

#### Scenario: right 负数

- **WHEN** 执行 `SELECT right('abcdef', -2)`
- **THEN** 返回 `cdef`

### Requirement: 带类型字面量位置与 CAST 列名

`type 'literal'` 形式的求值错误 MUST 携带字符串字面量的字节位置，服务端输出 `LINE/caret`。
未显式起别名时，`CAST` 表达式的输出列名 MUST 为声明类型名（如 `bool`、`int4`、`text`）。

#### Scenario: 布尔字面量错误

- **WHEN** 执行 `SELECT bool 'test'`
- **THEN** 返回 `22P02` 且位置指向 `'test'`

#### Scenario: CAST 列名

- **WHEN** 执行 `SELECT 0::boolean`
- **THEN** 输出列名为 `bool`

### Requirement: VARIADIC 边界与 format 错误位置

`concat(VARIADIC NULL::type[])` MUST 返回 NULL；`concat_ws`/`format` 遇到 NULL 数组
MUST 按零个参数处理。`VARIADIC` 参数不是数组时 MUST 返回 `42804` 与
`VARIADIC argument must be an array`。`format` 的语义错误 MUST NOT 附带位置。

#### Scenario: NULL 数组

- **WHEN** 执行 `concat(VARIADIC NULL::int[]) IS NULL`
- **THEN** 返回 true；`concat_ws(',', VARIADIC NULL::int[])` 返回空串

#### Scenario: 非数组

- **WHEN** 执行 `concat_ws(',', VARIADIC 10)`
- **THEN** 返回 `42804`

### Requirement: LIMIT/OFFSET 变体

`LIMIT ALL` MUST 等价于无限制。`OFFSET` 与 `LIMIT` MUST 允许任意顺序。
`FETCH FIRST n ROW[S] ONLY` MUST 等价 `LIMIT n`。
`FETCH FIRST ... WITH TIES` MUST 返回 `0A000`。

#### Scenario: 顺序与 ALL

- **WHEN** 执行 `SELECT ... OFFSET 2 LIMIT 2` 与 `SELECT ... LIMIT ALL`
- **THEN** 分别返回跳过 2 行后的 2 行与全部行

#### Scenario: FETCH ONLY

- **WHEN** 执行 `SELECT ... FETCH FIRST 2 ROWS ONLY`
- **THEN** 返回 2 行；`WITH TIES` 返回 `0A000`

### Requirement: Catalog 反查最小集

`pg_get_viewdef(view)` MUST 接受视图名或 oid 并返回创建视图时的 SQL。
`pg_index_has_property(index, prop)` MUST 接受索引名或 oid，返回已知属性布尔值或 NULL。
`pg_index_column_has_property(index, col, prop)` MUST 按 1-based 列序号返回
`asc`/`desc`/`nulls_first`/`nulls_last`/`orderable`/`returnable`/`search_array`/
`search_nulls`/`distance_orderable`。

#### Scenario: 视图定义

- **WHEN** 创建 `CREATE VIEW v AS SELECT id FROM t` 并执行 `pg_get_viewdef('v')`
- **THEN** 返回 `SELECT id FROM t`

#### Scenario: 索引属性

- **WHEN** 对默认升序索引执行 `pg_index_column_has_property('i',1,'asc')`
- **THEN** 返回 true；`desc` 返回 false

### Requirement: current_setting 与权限反查

`current_setting(name[, missing_ok])` MUST 返回当前会话参数；未知参数在
`missing_ok=true` 时返回 NULL，否则 `42704`。
`has_table_privilege([role,] table, privilege)` MUST 按超级用户/owner/grant 判定。
`has_schema_privilege`/`has_database_privilege`/`has_function_privilege` MUST 可调用
（当前为近似判定）。

#### Scenario: current_setting

- **WHEN** 执行 `current_setting('server_version')` 与 `current_setting('x', true)`
- **THEN** 返回 `16.0` 与 NULL

#### Scenario: 表权限

- **WHEN** 角色无 SELECT 时 `has_table_privilege` 返回 false，`GRANT SELECT` 后返回 true
- **THEN** 与权限表一致

### Requirement: 字符串与正则函数

`split_part(text, delim, n)` MUST 按 1-based（负数从末尾）返回分段，n=0 `22023`。
`initcap` MUST 按单词首字母大写；`translate` MUST 按字符映射/删除。
`regexp_replace` MUST 支持替换与 `g`/`i` 标志。
`regexp_matches` MUST 作为 SRF 返回匹配数组，`g` 返回全部匹配。

#### Scenario: split_part/initcap

- **WHEN** 执行 `split_part('a,b,c', ',', 2)` 与 `initcap('hello world')`
- **THEN** 返回 `b` 与 `Hello World`

#### Scenario: regexp

- **WHEN** 执行 `regexp_replace('foobarbaz','b..','X')` 与
  `regexp_matches('foobarbequebaz','(foo)(bar)')`
- **THEN** 返回 `fooXbaz` 与 `{foo,bar}`

### Requirement: Schema 对象与限定名

`CREATE/ALTER/DROP SCHEMA` MUST 管理 schema 元数据；`schema.table` MUST 作为独立对象名，
未知 schema MUST `3F000`。`DROP SCHEMA` 在存在对象且非 CASCADE 时 MUST `2BP01`；
CASCADE MUST 删除该 schema 前缀下的表/视图/序列。内建 `public`/`main` MUST 不可删除。

#### Scenario: 同名表跨 schema

- **WHEN** 创建 `app` schema 与 `app.t`，再创建 public `t`
- **THEN** 两个 `t` 互不影响

#### Scenario: DROP SCHEMA

- **WHEN** `app` 下有表时执行 `DROP SCHEMA app`
- **THEN** `2BP01`；`DROP SCHEMA app CASCADE` 后 `SELECT * FROM app.t` 返回 `3F000`

### Requirement: CREATE TABLE LIKE 与 to_timestamp

`CREATE TABLE ... (LIKE source, ...)` MUST 复制源表列名/类型/声明类型/not-null，
MUST NOT 复制默认值、约束、索引。`to_timestamp(numeric)` MUST 按 Unix 秒返回 timestamptz；
`to_timestamp(text, format)` MUST 支持 `YYYYMMDD`/`YYYY-MM-DD`/`YYYY-MM-DD HH24:MI:SS`。

#### Scenario: LIKE 列

- **WHEN** 执行 `CREATE TABLE dst (LIKE src, c BIGINT)` 并插入三列
- **THEN** dst 列顺序为 src 列 + c，类型保持一致

#### Scenario: to_timestamp

- **WHEN** 执行 `to_timestamp(0)` 与 `to_timestamp('20100309','YYYYMMDD')`
- **THEN** 返回 epoch 与 `2010-03-09 00:00:00`

### Requirement: EXPLAIN VERBOSE

`EXPLAIN (VERBOSE)` MUST 被接受，并在计划中输出基础 `Output:` 行；
不再返回 `0A000`。

#### Scenario: VERBOSE

- **WHEN** 执行 `EXPLAIN (VERBOSE, COSTS OFF) SELECT id FROM t`
- **THEN** 结果包含 `Output: id`，语句成功

### Requirement: search_path 解析

`SET search_path` MUST 接受已存在 schema 列表；未知 schema MUST `3F000`。
未限定读对象 MUST 按 search_path 顺序解析；未限定写对象 MUST 落到第一个 schema。
`current_schema` MUST 返回 search_path 首项。

#### Scenario: 写入与读取

- **WHEN** 创建 schema `sp`、`SET search_path=sp`，创建并查询 `t`
- **THEN** 实际对象为 `sp.t`；切回 public 后未限定 `t` 不存在

#### Scenario: 未知 schema

- **WHEN** `SET search_path=missing`
- **THEN** 返回 `3F000`

### Requirement: ADD PRIMARY KEY / SET SCHEMA

空表 `ALTER TABLE ... ADD PRIMARY KEY (cols)` MUST 设置主键并标记 NOT NULL；
空表 `SET SCHEMA s` MUST 将表迁移到 `s.table` 并更新索引元数据。
非空表上述操作 MUST 返回 `0A000`。

#### Scenario: 空表加主键

- **WHEN** 对空表执行 `ADD PRIMARY KEY (id)` 后插入重复 id
- **THEN** 第二次插入返回 `23505`

#### Scenario: 空表移动 schema

- **WHEN** 对空表执行 `SET SCHEMA moved`
- **THEN** `moved.table` 可访问，原表名不存在

### Requirement: DateStyle 输出

`SET datestyle` MUST 接受 `ISO`/`Postgres`/`SQL`/`German` 与 `MDY`/`DMY`/`YMD`；
日期输出 MUST 按当前会话样式格式化；默认 `ISO, MDY`。

#### Scenario: SQL/Postgres/German

- **WHEN** 设置 `SQL, MDY`、`Postgres, DMY`、`German` 后查询 `date '2010-03-09'`
- **THEN** 分别输出 `03/09/2010`、`09-03-2010`、`09.03.2010`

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

### Requirement: 主键变更与 DDL 迁移

`ALTER TABLE ... ADD PRIMARY KEY` MUST 支持非空表：MUST 校验主键列非 NULL 与值唯一，
MUST 把行键改写为编码后的主键并重建索引。`ALTER TABLE ... DROP CONSTRAINT <pkey>`
MUST 重新分配 rowid 并重建索引；被外键引用时 MUST 返回 `2BP01`，`CASCADE` 时
MUST 删除依赖外键。

#### Scenario: 非空表加主键

- **WHEN** 无主键表有 `(1, 'a')`、`(2, 'b')` 两行，执行
  `ALTER TABLE t ADD PRIMARY KEY (id)`
- **THEN** 可按主键查询/更新，重复主键返回 `23505`，NULL 返回 `23502`

#### Scenario: 删除主键

- **WHEN** 表有主键并存在数据，执行 `ALTER TABLE t DROP CONSTRAINT t_pkey`
- **THEN** 行仍可查询，允许插入重复原主键值，索引仍可命中

### Requirement: 列与约束 DDL

`ADD/DROP COLUMN IF [NOT] EXISTS` MUST 幂等；`RENAME CONSTRAINT` MUST 检测新旧名称
冲突；`VALIDATE CONSTRAINT` MUST 接受（所有约束始终校验）。
`ALTER COLUMN ... TYPE ... USING expr` MUST 用旧类型解码行、按表达式转换并按新类型
重写行与索引。

#### Scenario: USING 转换

- **WHEN** `v TEXT` 列包含 `'1'`、`'2'`，执行
  `ALTER TABLE t ALTER COLUMN v TYPE BIGINT USING v::BIGINT`
- **THEN** `sum(v)` 为 3，索引与后续写入按 BIGINT 工作

### Requirement: LIKE 选项不静默

`CREATE TABLE ... (LIKE source INCLUDING/EXCLUDING option)` 在未实现该选项时 MUST
返回 `0A000`，不得忽略选项继续建表。

#### Scenario: INCLUDING 明确报错

- **WHEN** 执行 `CREATE TABLE c (LIKE t INCLUDING DEFAULTS)`
- **THEN** 返回 `0A000`，不创建表

### Requirement: 扩展 DDL 迁移

`ALTER TABLE ... ADD COLUMN ... PRIMARY KEY/UNIQUE` MUST 在回填后建立约束；
主键列 `ALTER COLUMN ... TYPE [USING expr]` MUST 重写主键行键并重建索引。
`CREATE TABLE ... LIKE ... INCLUDING DEFAULTS/INDEXES` MUST 复制默认值、索引以及主键/
唯一约束；未实现的其他选项 MUST 返回 `0A000`。

#### Scenario: ADD COLUMN PRIMARY KEY

- **WHEN** 空表执行 `ALTER TABLE t ADD COLUMN id BIGINT PRIMARY KEY`
- **THEN** 后续重复 `id` 插入返回 `23505`

#### Scenario: LIKE INCLUDING

- **WHEN** 源表有默认值、主键与索引，执行
  `CREATE TABLE c (LIKE source INCLUDING DEFAULTS INCLUDING INDEXES)`
- **THEN** 新表有相同默认值、主键和索引定义，且数据从空开始

### Requirement: 约束有效性

`CHECK`/`FOREIGN KEY ... NOT VALID` MUST 跳过已有行校验但继续检查新写入；
`VALIDATE CONSTRAINT` MUST 校验已有行，成功后将 `pg_constraint.convalidated`
置 true，失败时保持 false。表元数据 MUST 持久化未校验约束集合，并兼容解码 v10
（视为全部已校验）。

#### Scenario: NOT VALID 与 VALIDATE

- **WHEN** 表已有违反 `n > 0` 的行，添加 `CHECK (n > 0) NOT VALID`
- **THEN** 添加成功、`convalidated = false`、新写入违反时返回 `23514`
- **AND** 修正旧行后 `VALIDATE CONSTRAINT` 成功，`convalidated = true`

### Requirement: LIKE INCLUDING ALL

`CREATE TABLE ... LIKE ... INCLUDING ALL` MUST 复制默认值、CHECK、索引/主键/唯一约束、
identity 序列、生成列与表/列注释；`STATISTICS`/`STORAGE` 在没有对应元数据时 MUST 为
无操作；未知选项 MUST 返回 `0A000`。

#### Scenario: INCLUDING ALL

- **WHEN** 源表有 identity、生成列、CHECK、索引与注释，执行 `LIKE source INCLUDING ALL`
- **THEN** 新表插入可用 identity，生成列计算相同，CHECK/索引可用，注释可查

### Requirement: 分区 ATTACH/DETACH

`ALTER TABLE parent ATTACH PARTITION child FOR VALUES ...` MUST 校验父子列定义与边界，
已有行越界时 MUST 返回 `23514` 且不建立分区关系。
`DETACH PARTITION` MUST 解除关系并保留子表数据；`CONCURRENTLY`/`FINALIZE` MUST
返回 `0A000`。

#### Scenario: attach/detach

- **WHEN** 子表有越界行时 ATTACH
- **THEN** 返回 `23514`
- **AND** 删除越界行后 ATTACH 成功，父表查询包含子表；DETACH 后父表不再包含，子表数据仍在

### Requirement: DEFERRABLE 明确不支持

`DEFERRABLE` 或 `INITIALLY DEFERRED` MUST 返回 `0A000`；
`NOT DEFERRABLE INITIALLY IMMEDIATE` MUST 被接受。

#### Scenario: DEFERRABLE

- **WHEN** 执行 `ALTER TABLE t ADD CONSTRAINT c CHECK (id > 0) DEFERRABLE`
- **THEN** 返回 `0A000`

### Requirement: 格式化函数

数字 `to_char(value, pattern)` MUST 支持 `9`/`0`/`,`/`.`/`FM`/`S`/`MI`/`PL`/`PR`
的常用组合，并按模式补位、前导零、千分位与四舍五入。
`to_date`/`to_timestamp` MUST 支持 `YYYYMMDD`、`YYYY-MM-DD`、`YYYY/MM/DD`、
`DD-Mon-YYYY`、`Mon DD, YYYY`、`MM/DD/YYYY` 与 `HH24:MI[:SS]` 时间后缀。

#### Scenario: 数字格式

- **WHEN** 执行 `to_char(1234.5, '9999.99')` 与 `to_char(1234, '9,999')`
- **THEN** 分别返回 ` 1234.50` 与 ` 1,234`

#### Scenario: 日期掩码

- **WHEN** 执行 `to_date('09-Mar-2010', 'DD-Mon-YYYY')`
- **THEN** 返回 `2010-03-09`

### Requirement: 规划器 GUC 与 EXPLAIN

`enable_*`、`parallel_*`、`vacuum_cost_*`、`jit*`、`constraint_exclusion` MUST 被接受并
`SHOW` 回显；MUST 在文档中标注不改变实际计划。未知参数 MUST 返回 `42704`。
`EXPLAIN` MUST 输出 `Filter`、`Sort Key`、`Group Key`、`Hash Cond`、`Limit` 行。

#### Scenario: GUC 回显

- **WHEN** 执行 `SET enable_seqscan = off; SHOW enable_seqscan`
- **THEN** 返回 `off`

#### Scenario: EXPLAIN 细节

- **WHEN** 对带 WHERE/ORDER BY/LIMIT 的查询执行 `EXPLAIN`
- **THEN** 输出包含 `Filter`、`Sort Key`、`Limit` 行
