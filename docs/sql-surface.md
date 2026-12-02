# SQL 覆盖面

本文件是 dayudb 支持范围的**唯一事实来源**。每条都经过实测（`dayudb <dir> -c '<sql>'`），
状态分三档：

- ✅ 支持
- ◐ 部分支持（有语义差异，见备注）
- ❌ 不支持（**必须是报错**；标 ⚠️ 的表示当前会返回错误结果，属于缺陷）

> 原则：不支持可以，但**不能猜**。返回错误优于返回错结果。⚠️ 项在 R1 中优先修成报错。

## 1. 语句

| 类别 | 语句 | 状态 | 备注 |
| --- | --- | --- | --- |
| 表 | `CREATE TABLE` | ✅ | **必须带主键**，否则 `0A000` |
| | `CREATE TABLE IF NOT EXISTS` | ✅ | |
| | `DROP TABLE [IF EXISTS] [CASCADE]` | ✅ | |
| | `TRUNCATE` | ✅ | 被外键引用时拒绝 |
| | `ALTER TABLE RENAME TO` / `RENAME COLUMN` | ✅ | |
| | `ALTER TABLE ADD/DROP COLUMN [IF NOT EXISTS/IF EXISTS]` | ✅ | |
| | `ALTER TABLE ALTER COLUMN SET/DROP DEFAULT` | ✅ | |
| | `ALTER TABLE ALTER COLUMN SET/DROP NOT NULL` | ✅ | |
| | `ALTER TABLE ADD CONSTRAINT`（`UNIQUE`/`CHECK`/`FOREIGN KEY`/`PRIMARY KEY`） | ✅ | 非空表加 PK 会重写行键并重建索引；CHECK/FK 支持 `NOT VALID`；`DEFERRABLE` 明确 `0A000` |
| | `ALTER TABLE DROP CONSTRAINT` | ✅ | 支持 DROP PRIMARY KEY（重分配 rowid）；有外键依赖需 `CASCADE` |
| | `ALTER TABLE RENAME CONSTRAINT` / `VALIDATE CONSTRAINT` | ✅ | `VALIDATE` 校验已有行并把 `convalidated` 置 true；UNIQUE 无需校验 |
| | `ALTER TABLE OWNER TO` | ✅ | |
| | `ALTER TABLE ... ALTER COLUMN ... [SET DATA] TYPE [USING expr]` | ✅ | 用旧类型解码行、按表达式转换、重写行 + 重建索引；主键列会重写主键行键 |
| | `ALTER TABLE ... DROP PRIMARY KEY`（简写） | ✅ | 等价于 `DROP CONSTRAINT <table>_pkey`；删后行键回退为隐藏 rowid |
| | `SMALLSERIAL` / `SERIAL` / `BIGSERIAL` | ✅ | 建表时创建 `<table>_<column>_seq`，`DROP TABLE/COLUMN` 级联删除 |
| | `GENERATED { ALWAYS \| BY DEFAULT } AS IDENTITY [(START WITH n INCREMENT BY n)]` | ✅ | 其他序列选项 `0A000`；`ALTER COLUMN ... ADD GENERATED` 未实现 |
| 数据 | `INSERT ... OVERRIDING SYSTEM/USER VALUE` | ✅ | 仅对 identity 列有意义 |
| 索引 | `CREATE [UNIQUE] INDEX`（复合、`ASC`/`DESC`） | ✅ | |
| | `CREATE INDEX ... WHERE <predicate>` | ✅ | 部分索引；谓词随元数据保存；`pg_index.indpred` 可查 |
| | 索引扫描 | ✅ | 首列等值时按前缀裁剪（`tests/index_prefix.rs`） |
| | `DROP INDEX` | ✅ | |
| 数据 | `INSERT ... VALUES` | ✅ | |
| | `INSERT ... SELECT` | ✅ | 源查询先物化；列数不匹配 `42601`；`ON CONFLICT`/`RETURNING` 可用 |
| | `CREATE TABLE [IF NOT EXISTS] [ (col...) ] AS SELECT` | ✅ | 结果为无主键表（rowid）；列名数量不匹配 `42601` |
| | `CREATE TABLE ... (LIKE source, ...)` | ✅ | 支持 `INCLUDING DEFAULTS/CONSTRAINTS/INDEXES/IDENTITY/GENERATED/COMMENTS/ALL`；`STATISTICS/STORAGE` 无可复制内容 |
| | `ALTER TABLE ... ADD PRIMARY KEY`、`SET SCHEMA` | ✅ | 非空表可用；ADD PK 重写行键/索引，SET SCHEMA 迁移数据；`ADD COLUMN ... PRIMARY KEY/UNIQUE` 也支持 |
| | `INSERT ... RETURNING` | ✅ | |
| | `INSERT ... ON CONFLICT DO NOTHING/DO UPDATE` | ✅ | 不支持 `ON CONSTRAINT` |
| | `INSERT ... DEFAULT VALUES` | ✅ | 一行的所有列取默认值/identity；无默认值的 `NOT NULL` 列仍报 `23502` |
| | `UPDATE ... [RETURNING]` | ✅ | |
| | `DELETE ... [AS alias] [RETURNING]` | ✅ | 指定别名后引用原表名 `42P01` |
| | `MERGE INTO ... USING ...` | ✅ | 不支持 `WHEN MATCHED AND`、`BY SOURCE` |
| 查询 | `SELECT`（`WHERE`/`GROUP BY`/`HAVING`/`DISTINCT`/`ORDER BY`/`LIMIT`/`OFFSET`） | ✅ | `LIMIT ALL`、`OFFSET` 在 `LIMIT` 前、`FETCH FIRST n ROWS ONLY`；`WITH TIES` 报 `0A000`；表达式 LIMIT/OFFSET 未支持 |
| | `FOR UPDATE` / `FOR SHARE` `[OF t]` `[NOWAIT\|SKIP LOCKED]` | ✅ | 行锁持有到事务结束；`NOWAIT` → `55P03`；`SKIP LOCKED` 先跳过再应用 `LIMIT` |
| | `INNER/LEFT/RIGHT/FULL/CROSS JOIN`、`ON`/`USING` | ✅ | 无 `NATURAL JOIN` |
| | `SELECT t.*` / `RETURNING t.*` | ✅ | 按别名或表名展开；未知限定符 `42P01` |
| | 派生表 `FROM (SELECT ...) alias` | ✅ | |
| | 标量/`IN`/`EXISTS`/相关子查询 | ✅ | |
| | `UNION/INTERSECT/EXCEPT [ALL]` | ✅ | |
| | `VALUES (...)` 作为查询体 | ✅ | |
| | CTE（`WITH ... AS`） | ✅ | 非递归：每次引用重新执行；递归（`WITH RECURSIVE`，见下）；`AS MATERIALIZED` → `0A000` |
| | `WITH RECURSIVE cte AS (非递归 UNION [ALL] 递归)` | ✅ | 不动点求值：CTE 绑定到上一轮增量；`UNION` 跨迭代去重、`UNION ALL` 不去重；上限 1000 轮 / 100 万行（`54001`）。**限制**：必须是 `UNION [ALL]` 链（`INTERSECT`/`EXCEPT` 与混用 `0A000`）、递归项恰好引用 CTE 一次（多次 `0A000`）、CTE 体上的 `LIMIT/OFFSET` `0A000`；`ORDER BY` 在迭代后排序 |
| | `LATERAL` | ✅ | 支持 `LATERAL (SELECT ...)` 与 `LATERAL fn(...)`：右侧每行用左侧**单行**作外层环境重建；`LEFT JOIN LATERAL ... ON true` 保留左侧行；`LATERAL` 后跟表名报 `42601`；非 LATERAL 的相关引用报 `42P01` |
| | 窗口函数（`OVER`） | ✅ | `row_number`/`rank`/`dense_rank` 与聚合（`sum`/`avg`/`count`/`min`/`max`/`array_agg`/`string_agg`/`bool_*`）+ `PARTITION BY`/`ORDER BY`；帧：`ROWS`/`RANGE`/`GROUPS` 的 `UNBOUNDED PRECEDING`/`n PRECEDING`/`CURRENT ROW`/`n FOLLOWING`/`UNBOUNDED FOLLOWING`。**限制**：`RANGE` 偏移帧要求单个数值 `ORDER BY` 键（否则 `0A000`）；`FILTER`、命名窗口、窗口套聚合 `0A000`；`WHERE/GROUP BY/HAVING/RETURNING` 里出现 `42P20`；非法帧组合 `42P20`/`22013` |
| | `DISTINCT ON (expr, ...)` | ✅ | 每组保留 `ORDER BY` 后的第一行；`ON` 表达式必须是 `ORDER BY` 前缀，否则 `42P10`；支持位置序号与聚合 |
| 对象名 | `schema.name`（`main`/`public`） | ✅ | 其他 schema → `3F000`；`pg_catalog`/`information_schema` 只读；三段名 → `42601` |
| 事务 | `BEGIN [ISOLATION LEVEL ...]` / `COMMIT` / `ROLLBACK` | ✅ | `SERIALIZABLE` → `0A000`；ACID 与隔离级别矩阵见 `acid.md` |
| | `SAVEPOINT` / `ROLLBACK TO` / `RELEASE` | ✅ | `ROLLBACK TO` 清除 aborted 状态，事务可继续使用 |
| | `SET TRANSACTION ISOLATION LEVEL` | ✅ | |
| 对象 | `CREATE/DROP VIEW` | ✅ | |
| | `CREATE/DROP MATERIALIZED VIEW`、`REFRESH` | ✅ | 非并发 `REFRESH` |
| | `CREATE/DROP SEQUENCE`、`nextval`/`currval`/`setval` | ✅ | |
| | `CREATE [OR REPLACE] FUNCTION`（`sql`/`plpgsql` 子集） | ✅ | 支持 `AS '...'` 与 `RETURN expression`；接受 `PARALLEL`/`LEAKPROOF`/`COST`/`ROWS`/`WINDOW`；无 `DECLARE`/循环/异常/`RAISE`；无重载 |
| | `CREATE/DROP TRIGGER` | ✅ | 仅 `FOR EACH ROW`；BEFORE 不能改写行 |
| | `CREATE TYPE ... AS ENUM` / `CREATE DOMAIN`、`ALTER TYPE`、`ALTER DOMAIN` | ✅ | ENUM 存标签文本但**按定义顺序**排序/比较（含 `MIN/MAX`）；`ALTER TYPE ADD VALUE [IF NOT EXISTS] [BEFORE|AFTER]`、`RENAME VALUE`；域约束（`CHECK`/`NOT NULL`/`DEFAULT`）**按当前域定义动态校验**，`ALTER DOMAIN SET/DROP NOT NULL`、`SET/DROP DEFAULT`、`ADD/DROP CONSTRAINT`、`VALIDATE CONSTRAINT`、`RENAME TO` 生效。**限制**：`ALTER DOMAIN ... OWNER TO`、`ALTER TYPE ... DROP VALUE` 未实现；`CREATE TYPE/DOMAIN` 需超级用户 |
| | `CREATE/DROP POLICY` | ✅ | 无 `ALTER POLICY` |
| | `CREATE/ALTER/DROP ROLE`、`ALTER ROLE ... RENAME`、`CREATE/DROP GROUP`、`SET SESSION AUTHORIZATION`、`SET/RESET ROLE`、`GRANT`/`REVOKE` | ✅ | 角色持久化 `SUPERUSER`/`LOGIN`/`CREATEROLE`/`CREATEDB` 与 **SCRAM-SHA-256 口令校验子**（`PASSWORD 'x'`/`PASSWORD NULL`）；多用户登录（`LOGIN` + 校验子，`NOLOGIN` 拒绝）；`SET SESSION AUTHORIZATION`/`SET ROLE`/`RESET ROLE`；表级权限与 **schema 级 `USAGE`/`CREATE`**（`GRANT ... ON SCHEMA` 持久化，`CREATE TYPE/DOMAIN` 要求 schema `CREATE`）；`pg_authid`/`pg_shadow` 投影 `rolpassword`。**限制**：单用户 CLI `--user/--password` 仍作为引导超级用户；`ALL TABLES IN SCHEMA` 已展开为表级授权、`ON DATABASE` 为空操作；`WITH GRANT OPTION`、`INHERIT`/`REPLICATION`/`BYPASSRLS` 属性未持久化；`pg_shadow.passwd` 对所有会话可见（视图无会话身份） |
| `CREATE/DROP TABLESPACE`、`TABLESPACE` 子句 | ❌ `0A000` | Fjall 只有一个数据目录，没有物理位置分离；明确报错而不是假装接受 |
| `ALTER TABLE ... SET/RESET (...)`、`SET TABLESPACE`、`CLUSTER ON` | ❌ `0A000` | 存储参数/物理重排在 LSM 引擎下没有对应实现 |
| `CREATE TEMP TABLE` | ✅ | 建在会话私有 schema `pg_temp_<pid>`：同名表跨会话互不冲突、其他会话不可见（`42P01`）、会话结束自动删除；持久 `CREATE TABLE` 仍落 `public`。**限制**：`ON COMMIT DELETE ROWS/DROP` 与异常退出后的残留清理未实现（`0A000`/文档） |
| Schema | `CREATE/ALTER/DROP SCHEMA`、`schema.table`、`search_path`、`ALTER SCHEMA RENAME` | ✅ | 规范名 `public`/`main`；未限定表/视图/序列/索引/类型/函数按路径解析；rename 迁移数据与依赖对象 |
| 分区 | `PARTITION BY RANGE/LIST/HASH`、`PARTITION OF ... FOR VALUES`/`DEFAULT`、`ATTACH/DETACH PARTITION` | ◐ | 父表 `INSERT/SELECT/UPDATE/DELETE/COPY/TRUNCATE` 覆盖子表；ATTACH 校验列/边界；**分区裁剪**（RANGE/LIST，`OR`/`NOT` 与非分区键条件不裁剪，`DEFAULT` 分区始终保留）；`HASH` 按 `MODULUS/REMAINDER` 路由（哈希函数为内部实现，`DEFAULT` 兜底）。**限制**：子表自身不做 HASH/DEFAULT 边界校验（直接写子表不拦）、无分区级索引；父表 `CREATE INDEX`/`MERGE`/`ON CONFLICT` 报 `0A000`（在子表上操作） |
| 优化 | `ANALYZE`、`EXPLAIN`、`EXPLAIN ANALYZE` | ✅ | 无 `EXPLAIN (BUFFERS)` |
| 会话 | `SET`/`SHOW`/`RESET` | ✅ | 白名单与语义见 `compatibility.md` 8.6；`DateStyle` 支持 ISO/Postgres/SQL/German 与只给 MDY/DMY/YMD；`SET LOCAL` 事务内有效 |
| `PREPARE`/`EXECUTE`/`DEALLOCATE` | ✅ | 会话级，跨连接不保留 |
| | `DECLARE CURSOR`/`FETCH`/`MOVE`/`CLOSE` | ✅ | |
| | `LISTEN`/`UNLISTEN`/`NOTIFY` | ✅ | 与 PG 一致：**提交时生效、回滚丢弃**（含 `ROLLBACK TO SAVEPOINT`），同事务内相同 `(channel,payload)` 只投递一次；频道名小写化。进程内内存实现，重启后订阅与未投递通知丢失；无跨节点 |
| | `COPY ... FROM/TO <file>` | ✅ | 文本与 CSV 格式；`WITH (FORMAT csv, HEADER, DELIMITER, NULL, QUOTE)`（`ESCAPE` 须等于 `QUOTE`）；需超级用户；`FORMAT binary`/`FORCE_QUOTE` 等 `0A000` |
| | `COPY ... FROM STDIN` / `TO STDOUT` | ✅ | 文本与 CSV（含引号内换行、`HEADER`）；`BINARY` `0A000`；CSV 一次性缓冲后解析 |
| 其它 | `SET TRANSACTION` 事务特性 | ✅ | |
| | `LOCK [TABLE] t IN <mode> MODE [NOWAIT]` | ✅ | 8 种模式按 PostgreSQL 冲突矩阵（表级）；事务外 `25P01`；`NOWAIT` → `55P03` |

## 2. 表达式与运算符

| 能力 | 状态 | 备注 |
| --- | --- | --- |
| 比较 `= <> < <= > >=` | ✅ | 要求两侧同类型（见第 4 节） |
| 算术 `+ - * / %` | ✅ | |
| `AND`/`OR`/`NOT`、三值逻辑 | ✅ | |
| `IS [NOT] NULL` / `IS [NOT] TRUE/FALSE/UNKNOWN` | ✅ | 三值逻辑 |
| `IN (list)` / `IN (subquery)` | ✅ | 两侧类型不匹配返回 `42804`，不静默返回空集 |
| `= ANY (array)` / `<> ALL (array)` | ✅ | 三值逻辑；数组元素按文本数组或 `1 2` 形式解析 |
| `BETWEEN` / `NOT BETWEEN` / `BETWEEN SYMMETRIC` | ✅ | 边界含等号 |
| `LIKE` / `NOT LIKE` | ✅ | `ESCAPE` → `0A000` |
| `ILIKE` / `NOT ILIKE` | ✅ | 大小写折叠后按 LIKE 匹配 |
| `~` / `!~`（正则） | ✅ | |
| `\|\|`（字符串拼接） | ✅ | NULL 传播；非文本 → `42883` |
| 数组列 `TEXT[]`/`INT[]`/`BIGINT[]`/`BOOLEAN[]`/`DOUBLE PRECISION[]` | ✅ | 存储为规范字面量，写入按元素类型校验；`arr[i]` 下标（1-based，越界/NULL → NULL）；`array_length`/`cardinality`/`array_append`/`array_prepend`/`array_cat`/`array_to_string`；`unnest`、`= ANY`、`<> ALL`。**不支持**：多维（`0A000`）、其他元素类型（`0A000`，如 `numeric[]`/`smallint[]`）、数组排序比较与 `ORDER BY`（`0A000`）、`@>`/`<@`/`&&`、切片 |
| 非数组基值的下标 | ✅ 按类型拒绝 | 非数组表达式 `42804`；仅目录 view 的 `int2vector`/`oidvector` 列与 `indkey` 等向量列保留宽松行为（psql `\d` 依赖） |
| 嵌套深度 | ✅ | 查询/函数 16、表达式 32、JSON 512；超限 `54001`（不再栈溢出） |
| `type 'literal'`（`bool`/`int2`/`int4`/`int8`/`float4`/`float8`/`numeric`/`text`/`varchar`/`char`/`uuid`/`jsonb`/日期时间） | ✅ | 走显式 CAST；`numeric` 保留字面量 scale |
| `EXPLAIN [(options)]` | ✅ | 支持 `ANALYZE`/`COSTS`/`FORMAT TEXT`/`VERBOSE`（基础 Output 行）；计划细节仍简化 |
| 进制字面量 `0b`/`0o`/`0x` | ✅ | 也用于字符串→整数的隐式转换 |
| `FROM ... AS x(a, b)`（表/派生表/函数） | ✅ | 数量不匹配 `42601` |
| `pg_input_is_valid(text, type)` | ✅ | |
| `VACUUM [ANALYZE] [table]`、`VACUUM (ANALYZE, VERBOSE)` | ✅ | `ANALYZE` 真跑统计；普通 `VACUUM` 是空操作（Fjall 无回收）；`FULL`/`FREEZE` 与未知选项 `0A000` |
| `CREATE TABLE ... INHERITS` | ❌ `0A000` | 表继承不支持 |
| `CASE`（简单/搜索） | ✅ | |
| `CAST(x AS t)` / `x::t` | ✅ | |
| `DEFAULT` | ✅ | `INSERT ... VALUES (DEFAULT)`、`UPDATE ... SET c = DEFAULT`、`INSERT ... DEFAULT VALUES`；其它位置 `42601` |
| `ORDER BY` 位置序号 | ✅ | 按输出列解析；越界 `42P10` |
| `ORDER BY ... NULLS FIRST/LAST` | ✅ | 默认与 PG 一致：`ASC` → NULLS LAST，`DESC` → NULLS FIRST；聚合内 `ORDER BY` 与集合运算同样生效；`CREATE INDEX ... NULLS FIRST/LAST` 仍 `0A000` |
| `GROUP BY` 位置序号 | ✅ | 按输出列解析；越界 `42P10`；引用聚合 `42803` |
| `LIMIT ALL` | ✅ | 等价于不限制；见第 1 节 `SELECT` |
| 列通配 `t.*` | ✅ | `SELECT t.*` / `RETURNING t.*` 按别名或表名展开；未知限定符 `42P01` |
| `ANY(array)` / `ALL(array)` | ✅ | `= ANY(array)` / `<> ALL(array)`；数组**值**来自 `array[...]`/`array_agg`，数组**列**仍 `0A000` |

## 3. 函数

实测存在的函数（`exec.rs::eval_scalar_function` 与 `eval_function`）：

| 类别 | 函数 |
| --- | --- |
| 聚合 | `count`（含 `count(*)`）、`sum`、`avg`、`min`、`max`、`array_agg`、`string_agg`、`json_agg`、`jsonb_agg` |
| 条件 | `coalesce`、`greatest`、`least`、`nullif`、`num_nulls`、`num_nonnulls` |
| 数组/集合 | `array[...]`、`unnest`、`generate_subscripts`、`generate_series`、`array_agg`（含 `ORDER BY`）、`bool_and`、`bool_or` |
| 字符串 | `length`/`char_length`/`character_length`、`octet_length`、`upper`、`lower`、`substr`/`substring`、`replace`、`trim`/`btrim`/`ltrim`/`rtrim`、`split_part`、`initcap`、`translate`、`regexp_replace`、`regexp_matches`、`concat`、`concat_ws`、`quote_literal`、`format`、`left`、`right`、`strpos`/`position`（含 `POSITION(x IN y)`）、`repeat`、`reverse`、`lpad`、`rpad` |
| 数学 | `abs`、`mod`、`sqrt`、`power`、`round`、`floor`、`ceil`/`ceiling`、`trunc` |
| 时间 | `now`、`current_timestamp`、`current_date`、`current_time`、`localtimestamp`、`to_date`/`to_timestamp`（`YYYYMMDD`、`YYYY-MM-DD`、`YYYY/MM/DD`、`DD-Mon-YYYY`、`Mon DD, YYYY`、`MM/DD/YYYY` 及 `HH24:MI[:SS]` 时间后缀）、`to_char`（日期时间与数字模式）、`extract(field from value)`（`year`/`month`/`day`/`hour`/`minute`/`second`/`quarter`/`doy`/`dow`/`isodow`/`epoch`） |
| 序列 | `nextval`、`currval`、`setval` |
| JSON | `jsonb_typeof`、`jsonb_array_length`、`jsonb_extract_path[_text]`、`jsonb_pretty`、`jsonb_strip_nulls`、`jsonb_build_object`、`json_build_object`、`to_json`、`to_jsonb` |
| 会话 | `version`、`current_schema`、`current_database`、`current_catalog`、`current_user`、`session_user`、`user`、`current_role`（均支持无括号关键字写法）、`pg_backend_pid`、`shobj_description`/`obj_description`/`col_description`（返回 NULL） |
| Catalog 辅助 | `format_type`、`pg_get_expr`、`pg_get_indexdef`、`pg_get_constraintdef`、`pg_table_is_visible`、`pg_type_is_visible`、`pg_function_is_visible`、`pg_get_userbyid`、`pg_get_serial_sequence`、`pg_encoding_to_char`、`pg_partition_ancestors`、`pg_size_bytes`、`pg_size_pretty`、`pg_input_error_info`（表函数）、`pg_get_viewdef`、`pg_index_has_property`、`pg_index_column_has_property`、`current_setting`、`has_table_privilege`/`has_schema_privilege`/`has_database_privilege`/`has_function_privilege`、`_pg_expandarray`；`pg_size_bytes` 对非法单位返回 DETAIL/HINT，`pg_size_pretty` 按 PG 单位边界 |

**仍不存在**（会报 `42883`）：`date_trunc`、`age`、`random`、
`md5`/`sha256`、`encode`/`decode`、`split_part`、`initcap`、`translate`。

`VARIADIC array_expr` 参数（`format`/`concat`/`concat_ws` 等）在调用前展开为普通参数；
`FROM` 表函数的参数不支持 `VARIADIC`；`concat(VARIADIC NULL)` 返回 NULL，非数组参数 `42804`。
`format` 支持 `%[n$][-0][width][.precision]s/I/L`，
宽度/精度可用 `*` 从参数取；聚合结果可嵌套在 `format` 等标量函数参数中。

**语义说明**：

- `round` 对 `NUMERIC` 使用「四舍五入、远离零」（`2.5 → 3`、`-2.5 → -3`），与 PG 一致；
  对 `DOUBLE` 使用 `f64::round`。
- `length` 按字符计数，`octet_length` 按字节。
- `extract` 返回 `NUMERIC`，字段名不认识时返回 `22023`。
- 字符串函数遇到 `NULL` 返回 `NULL`（`concat` 例外，跳过 `NULL`）；非文本参数报 `42804`。
- 数组只存在于运行期（`array[...]`、`array_agg`、`'{}'::int[]`），不能作为列类型存储；
  只支持文本数组格式，数组运算符（`@>`/`&&`/下标）未实现。`generate_series` 支持表达式与 `FROM` 位置
  （整数参数、可选步长）；`FROM unnest(array)` 也可用；嵌套 SRF 参数只在投影中展开，
  `FROM` 中嵌套 SRF 返回 `0A000`。
- `unnest` 可接受 `{a,b}` 或 int2vector 风格 `1 2`；`generate_subscripts` 只支持一维。

`DEFAULT now()` 这类写法在 DDL 阶段不报错，到 `INSERT` 时才会求值。

## 4. 静默错误

### 4.1 已修复（2026-11-29，回归：`crates/dayudb/tests/sqllogictest/strictness.slt`）

| 场景 | 原行为 | 现行为 |
| --- | --- | --- |
| 窗口函数 `OVER` | 子句被丢弃，`row_number` 恒为 1 | 已实现（含帧子句）；窗口套聚合 `0A000` |
| `GROUP BY <序号>` | 序号当常量，只产出一组 | 按输出列解析 |
| `ORDER BY <序号>` | 序号 ≥2 时排序被忽略 | 按输出列解析 |
| 文本→数值/日期/布尔字面量 | `42804` | 按目标类型解析（数值支持进制/空格） |
| `IN` 列表类型不匹配 | 静默返回空集 | `42804` |

### 4.2 仍需注意

- `unknown` 语义尚未覆盖函数参数：BETWEEN 已支持；`some_date_col IN ('xxx')` 与比较位置已支持，
  但 `f('2020-01-01')` 这类参数仍按 `TEXT` 传。
- 未支持的构造一律按第 1、3 节报错；发现新问题时的验收标准是「报错，而不是近似结果」。

## 5. 与 PostgreSQL 的语法差异

| 差异 | 说明 |
| --- | --- |
| 无主键表 | 隐藏 rowid 行标识；`SELECT *`/`t.*`/`RETURNING *` 不暴露；快照/CDC 保留计数器，dump 重新分配；`ON CONFLICT`/`MERGE` 可用；分区父表用每子表计数器；无 `ctid` |
| 声明类型的语义 | 写入按声明校验：`VARCHAR(n)`/`CHAR(n)` 超长 `22001`、`SMALLINT`/`INTEGER` 越界 `22003`、`REAL` 溢出 `22003`；显式 `CAST` 按 PG 截断 |
| `CHAR(n)` | 去尾随空格、不补齐、比较按文本语义（偏离；见 `type-mapping.md`） |
| 单语句 | 嵌入式 API 一次只能一条语句；多语句只在服务端 Simple Query 中拆分 |
| 标识符大小写 | 未加引号折叠为小写，与 PG 一致 |
| `$n` 参数 | 支持，位置从 1 开始 |
| 求值错误位置 | 函数调用/`||`/带类型字面量可输出 `LINE/caret`；`length`/`||` 使用 PG 类型名与 HINT；显式 CAST 列名取声明类型 |
| `right(text, n)` | `n` 为负时跳过前 `\|n\|` 个字符（与 PG 一致） |
| 注释 | `--` 与 `/* */`；块注释支持嵌套 |
| 美元引号 | `$$ ... $$`、`$tag$ ... $tag$` |

## 6. 相关测试

- SQL 金标：`crates/dayudb/tests/sqllogictest.rs`（runner + 内联用例）
- 分里程碑：`crates/dayudb/tests/m1.rs` … `m6.rs`、`merge.rs`、`pitr.rs`、`persistence.rs`
- 协议：`crates/dayudb-server/tests/protocol.rs`
- pg_regress 适配子集：`tests/pg_regress/sql/dayudb_basic.sql`
