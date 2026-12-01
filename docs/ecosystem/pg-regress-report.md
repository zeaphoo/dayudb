# PostgreSQL 回归首轮报告（2026-12，report-only）

## 方法

- 语料：PostgreSQL **18.6** 源码（`REL_18_6`，sha256 固定），231 个 schedule 测试。
- 驱动：系统 `pg_regress --use-existing`，逐文件串行、单测 25s 超时；
  `--launcher` 清掉 pg_regress 强制的 `PGTZ/PGDATESTYLE/PGOPTIONS`
  （dayudb 只支持 UTC/ISO，否则握手阶段就会被拒绝）。
- 用户：`dayudb`（bootstrap 超级用户），避免权限噪声。
- 服务器崩溃后自动重启并记录；输出在 `target/pg-report/`（不提交）。

复现：

```bash
scripts/pg-report                    # 全量
scripts/pg-report test_setup boolean # 子集
```

## 首轮结果（深度守卫修复前）

| 指标 | 数值 |
| --- | --- |
| 测试文件 | 231 |
| 整文件通过 | **0** |
| a 明确不支持 | 200 |
| b 语义差异 | 1 |
| d 超时/崩溃 | 30 |
| 服务器崩溃重启 | 1（`sanity_check`），另一次运行中 `jsonb` 崩溃 |

**注意**：整文件通过为 0 不代表语句级 0 通过——每个文件只要有一条不支持语句就会 diff。
首轮真正的产出是下面的错误排行与崩溃清单。

## Top 错误（按出现次数）

| 次数 | 错误 | 根因 |
| --- | --- | --- |
| 10112 | `relation "..." does not exist` | `test_setup` 失败后的级联 |
| 2256 | `only a single SQL statement is supported` | `type 'literal'` 形式（`bool 't'`、`int2 '1'`…）未支持 |
| 1950 | `current transaction is aborted` | 上一条错误后的级联 |
| 1639 | `expected ")"` | `CREATE TABLE ... (LIKE ...)`、约束/类型写法差异 |
| 1634 | `EXPLAIN options are not supported` | `EXPLAIN (COSTS OFF)` 等选项 |
| 1295 | `expected TABLE, INDEX, VIEW or SEQUENCE after CREATE` | `TEMP/UNLOGGED/TABLESPACE/SCHEMA` 等 |
| 969 | `tables without PRIMARY KEY are not supported` | dayudb 的建表约束（无主键表） |
| 944 | `expected TABLE after ALTER` | `ALTER TABLE ... SET (...)`/`CLUSTER` 等 |
| 658 | `expected a SQL statement` | `COPY ... FROM 'file'` 等服务端文件 COPY |
| 626 | `unexpected character "@"` | jsonpath/数组/全文运算符（`@?`、`@@` 等） |
| 620 | `unrecognized configuration parameter` | 测试专用 GUC（`allow_in_place_tablespaces` 等） |
| 403 | `function jsonb_path_query does not exist` | jsonpath 函数面 |

## `test_setup` 的阻塞点（决定整轮能否有意义）

1. **无主键表**：`CREATE TABLE CHAR_TBL(f1 char(4))` 直接 `0A000`，后续所有表都不存在。
2. **`type 'literal'`**：`bool 't'`、`int2 '1'` 等被当成两条语句。
3. **`GRANT ALL ON SCHEMA`**：只支持表级权限。
4. **`CREATE TABLESPACE` / `SET allow_in_place_tablespaces`**：不支持/未知参数。
5. `CREATE TEMP TABLE` / `UNLOGGED`：不支持。

结论：在不动「必须有主键」这条设计约束的前提下，上游 231 个文件**无法作为整体门禁**；
只能做语句级统计，或维护一份改写过的兼容子集。

## 首轮发现的崩溃（已修复）

| 场景 | 原行为 | 修复 |
| --- | --- | --- |
| `-(-9223372036854775808)` | `attempt to negate with overflow` 线程 panic | `checked_neg` → `22003` |
| `INTERVAL '... 巨大数值'` | `attempt to multiply with overflow` panic | `checked_mul/checked_add` → `22007` |
| 深层 JSON（`jsonb` 测试） | **进程栈溢出，服务器 abort** | JSON 解析深度上限 1000 → `54001` |
| 递归 SQL 函数（`infinite_recurse`） | **进程栈溢出，服务器 abort** | 查询/函数递归深度上限 64 → `54001` |
| 深层括号表达式 | 栈溢出 | 表达式/查询嵌套深度上限 64 → `54001` |

修复后：

- `infinite_recurse` 成为**首个整文件通过**的上游测试（错误消息与 PG 一致：
  `ERROR: 54001` / `stack depth limit exceeded`）。
- `jsonb`、`sanity_check` 不再触发服务器重启。

## 优先修复清单（按解锁面排序）

1. **`type 'literal'` 字面量**（2256 次）：支持 `bool/int2/int4/int8/float4/float8/numeric/
   varchar/text/bytea/date/time/timestamp/timestamptz/interval/uuid/jsonb`。
2. **`EXPLAIN (COSTS OFF)` 等选项**（1634 次）：至少解析 `ANALYZE/VERBOSE/COSTS`，
   `COSTS OFF` 时省略 cost/rows。
3. **`CREATE TEMP/UNLOGGED` 与 `TABLESPACE`**（1295 次）：TEMP 可做会话级临时表；
   `UNLOGGED`/`TABLESPACE` 可先明确报错并让上游测试裁剪。
4. **无主键表**（969 次）：需要隐藏 rowid/行键方案，是**设计级决策**；
   不支持则上游回归只能做子集。
5. **`ALTER TABLE ... SET (...)`、`CLUSTER`**（944 次）：可先报 `0A000` 并在测试中裁剪。
6. **运算符**（`@?`/`@@`/`&`/`#` 等）：jsonpath/全文/位运算，按冻结清单处理。
7. **`getdatabaseencoding()`、`jsonb_path_*`、`pg_stat*` 列**：低成本函数/视图补齐。

## 结论

- 回归框架可用，且已经抓到真实崩溃（这是本轮最大收益）。
- 在「无主键表」决策之前，上游全量只能作为 **report-only + 语句级统计**，
  不适合作为 CI 硬门禁。
- 建议下一步先做 1、2（低成本、解锁上千条语句），再评估 4（无主键表）是否进入路线图。

## 修复后复测（子集：test_setup, boolean, int2, int4, int8, float4, numeric, explain）

- `type 'literal'` 相关错误从全量的 2256 次降到该子集 22 次；剩余主要是
  `FROM ... AS f(a, b)` 的别名列清单（不是字面量问题）。
- `EXPLAIN options` 错误在该子集为 0；`EXPLAIN (COSTS OFF)` 已可用。
- `relation ... does not exist` 从全量 10112 降到 348（仍由 `test_setup` 的无主键表导致）。
- 剩余 Top：`current transaction is aborted`（级联）、`tables without PRIMARY KEY`、
  `function explain_filter/width_bucket/to_char does not exist`。

## 批 2 修复后复测（test_setup, boolean, int2, int4）

- `pg_input_is_valid` / `IS TRUE` / 进制字面量 / 别名列清单相关错误：清零或降到个位数；
- 剩余 Top：`relation ... does not exist`（129，仍是 test_setup 无主键表级联）、
  `tables without PRIMARY KEY`（16）、`COPY ... FROM 'file'`（服务端文件 COPY，7）、
  `value out of range`（与 PG 仅文案差异）。

## 批 3 修复后复测（test_setup）

`test_setup` 现在能越过以下语句：

- `GRANT ALL ON SCHEMA public TO public`（空操作）
- `SET allow_in_place_tablespaces`（接受）
- `CREATE TABLESPACE ... LOCATION ''`（空操作）
- `CREATE TEMP TABLE`（按普通表）
- `VACUUM`（空操作）

它在**第一条无主键表** `CREATE TABLE CHAR_TBL(f1 char(4))` 处停下：
`tables without PRIMARY KEY are not supported`，后续 `COPY`/`INSERT` 因表不存在级联失败。
因此 `test_setup` 的最后一个阻塞点就是无主键表（已按用户要求放到最后）。

## 无主键表方案

`test_setup` 的最后一个阻塞点（无主键表）已有设计提案：
`openspec/changes/2026-12-02-rowid-tables/`（隐藏 rowid、每表计数器、
行键/索引/CDC/备份影响、测试矩阵与实施顺序）。

## 批 4：无主键表 + CTAS + 字面量转换

`test_setup` 现在只剩**冻结/不支持的特性**：

- `point` / `path` 等几何类型（冻结）
- `CREATE TABLE ... INHERITS`（表继承，明确 `0A000`）

无主键表、`CREATE TABLE AS SELECT`、文本→数值字面量、`varchar(n)` 尾随空格、
`COPY` 文件、TABLESPACE/GRANT/TEMP 空操作均已通过；`test_setup` 不再是
“无主键表”级联失败，而是逐条特性差异。

## 批 5：无主键分区表与函数 RETURN

- 无主键 `PARTITION BY` 已支持；`test_setup` 的分区建表不再因主键缺失失败。
- 父表 `INSERT/SELECT/UPDATE/DELETE/COPY/TRUNCATE` 已覆盖子表；子表各自维护 rowid。
- SQL 标准 `CREATE FUNCTION ... RETURN expression` 与 `PARALLEL SAFE`/`LEAKPROOF` 已接受。
- `test_setup` 现在只剩一个差异：`fipshash(bytea)` 与 `fipshash(text)` 重载，
  dayudb 不支持函数重载，第二条返回 `42723`（显式不支持，不静默覆盖）。

## 批 6：小项清理（嵌套注释、布尔、文本函数）

全量跑在 129/231 附近被环境终止；改为按 8–10 个文件分批，每批前后观察 `free`，
单批峰值 RSS 约 2 GB。以下为已单独复测的文件：

| 文件 | 结果 | 剩余差异 |
| --- | --- | --- |
| `comments` | ✅ 整文件通过 | 无（嵌套块注释已支持） |
| `delete` | b（行为差异） | 只有错误位置 `LINE/caret`，语义与 `42P01` 已一致 |
| `boolean` | b | 错误位置、`pg_input_error_info` 的 SRF、`0::boolean` 列名 |
| `text` | a | `variadic` 数组、`format` 少数边界、`length(42)` 等 |

本批落地：嵌套块注释、`POSITION(x IN y)`、`DELETE ... AS alias`、函数表达式列名、
布尔输入前缀/`booleq`/`boolne`/`integer→boolean`/`boolean::text`、`||` 优先级与
文本侧转换、`concat_ws`、`quote_literal`、`format` 子集、`to_date('YYYYMMDD')`。

下一步优先级：`format` 的 variadic 数组参数、`CREATE INDEX`/`ALTER TABLE` 的语法缺口、
`pg_input_error_info` 的 SRF，以及 `to_char`（覆盖多但实现量大）。

## 批 7：集合/大小函数与数值字面量

- 新增 `generate_series`（表达式 SRF）、`num_nulls`/`num_nonnulls`、
  `pg_size_bytes`/`pg_size_pretty`。
- 超出 `i64` 的整数字面量改为 `NUMERIC`；`i64::MIN` 文本转换修复；
  无修饰符 `numeric` 的显式 CAST 保留 scale。
- 运行第 140–147 个 schedule 文件（`dbsize`、`merge`、`misc_functions`、`sysviews`、
  `tsrf`、`tid*`）：均未整文件通过，但错误类从“函数不存在”转向
  `variadic`/`FROM generate_series`/`tid` 类型/`DECLARE` 段等明确缺口。
- `dbsize` 已能执行全部 `pg_size_bytes` 输入，剩余是 `pg_size_pretty` 在个别
  单位边界的舍入差异与 numeric 输出格式；`tsrf` 还缺 `FROM generate_series` 和嵌套 SRF。

## 批 8：表函数与嵌套 SRF

- `FROM generate_series(...)`、`FROM unnest(array)` 已返回真实行；未知表函数改为 `42883`。
- 投影中的 SRF 参数可递归展开（如 `generate_series(1, generate_series(1,3))`），
  多个 SRF 参数按位置 zip，标量广播。
- `FROM` 中嵌套 SRF 返回 `0A000`，文案与 PG 一致。
- `tsrf` 前半部分已能执行；剩余差异为 `EXPLAIN (VERBOSE)`、多个顶层 SRF 的
  ProjectSet 交错顺序，以及聚合/HAVING 中的 SRF。

## 批 9：VARIADIC 数组参数

- `format`/`concat`/`concat_ws` 的 `VARIADIC array[...]` 已展开；NULL 数组展开为零参数。
- `text` 的 `variadic` 相关语法错误已消失，剩余为 `format` 宽度/精度修饰符
  （`%*s`、`%-10s`）、`string_agg`、`length(42)` 错误措辞与 `BIGINT || DOUBLE`。

## 批 10：`string_agg`

- 聚合白名单/执行器支持 `string_agg(value, delimiter)`，忽略 NULL，支持聚合内 `ORDER BY`。
- `text` 剩余差异集中在 `format` 宽度/精度（`%*s`、`%-10s`）、`length(42)` 错误措辞、
  `BIGINT || DOUBLE` 的错误文本，以及 `pg_input_error_info` 等 SRF。

## 批 11：`format` 宽度/精度与聚合嵌套

- `format` 支持位置、`-` 标志、宽度（数字/`*`）、精度（`.n`/`.*`）、NULL 宽度。
- 聚合收集/求值可进入 `VARIADIC` 与非聚合函数参数，
  `format(string_agg('%s', ','), VARIADIC array_agg(v))` 已可用。
- `text` 现在只剩 3 类错误：`length(42)` 的报错文案、`3 || 4.0` 的类型名/提示、
  `'{}'::int[]` 数组 CAST；均为错误文本/数组类型标记问题，不再是函数缺失。

## 批 12：数组 CAST

- `CastType` 记录 `[]` 后缀；`'{}'::int[]`/`'{1,2}'::int[]` 保留文本数组表示。
- `concat(VARIADIC '{}'::int[])`、`unnest` 可使用数组 CAST。
- `text` 只剩两条错误文本/位置差异：`length(42)` 的 `function length(integer) does not exist`
  与 `3 || 4.0` 的 `integer || numeric`（均缺少 LINE/caret 与 HINT）。

## 批 13：`pg_input_error_info`

- `pg_input_error_info(text, type)` 现为 4 列表函数，复用 `pg_input_is_valid` 的类型映射。
- `boolean` 复测已无 `+ERROR`，仅剩错误位置/输出列名差异（分类 b）。
- 剩余 `boolean` 差异：`LINE/caret` 位置、`0::boolean` 的列名 `bool`、部分格式化输出。

## 批 14：`dbsize` 整文件通过

- `pg_size_pretty` 按 PG 的 `10×1024` 边界与半数舍入；numeric 走 i128 整数算法，
  `11528652096115048447` 不再丢末位。
- `pg_size_bytes` 非法单位带 DETAIL/HINT，溢出/无限指数分别返回 `22003`。
- `numeric` CAST 保留自然 scale，`VALUES (10::numeric)` 显示 `10` 而不是 `10.000000000`。
- `dbsize` 成为第三个整文件通过的上游测试（前两个：`comments`、`infinite_recurse`）。

## 批 15：CTAS 列名列表

- `CREATE TABLE ctv_data (v, h, c, i, d) AS VALUES ...` 已支持。
- `psql_crosstab` 从“建表语法失败”推进到 `to_char`/窗口函数缺失；窗口函数仍是冻结项。

## 批 16：角色选项与 SESSION AUTHORIZATION

- 角色元数据 v2 持久化 `CREATEROLE`/`CREATEDB`，v1 向后解码。
- `CREATE/ALTER ROLE` 接受 REPLICATION/BYPASSRLS/CONNECTION LIMIT/VALID UNTIL/IN ROLE 等；
  CREATEROLE 角色可执行角色 DDL。
- `SET SESSION AUTHORIZATION role|DEFAULT` 可切换会话用户。
- `create_role` 的权限级联错误消失，剩余 `CREATE SCHEMA`、`GRANT ... ON DATABASE`、
  `shobj_description` 等明确缺口。

## 批 17：会话关键字与注释描述

- `current_user`/`current_schema`/`current_database` 等支持无括号写法。
- `shobj_description`/`obj_description`/`col_description` 返回 NULL。
- `create_role` 剩余 `GRANT CREATE ON DATABASE`、`CREATE DATABASE`、`COMMENT ON` 等明确缺口。

## 批 18：GROUP 别名

- `CREATE/DROP GROUP` 映射为无 LOGIN 的 ROLE；`GRANT/REVOKE ... GROUP` 可用。
- 含 `test_setup` 的批量复测：`select_views` 仍卡在视图依赖/几何类型；
  `guc` 卡在 GUC 白名单；`dependency` 仍缺 `DROP OWNED`/`REASSIGN OWNED`/`MAINTAIN`。

## 批 19：注释、数据库权限与角色重命名

- `COMMENT ON` 持久化到 `!cat/cmt/`；`shobj_description`/`obj_description` 可读取。
- `GRANT ... ON DATABASE/SCHEMA` 接受；表级 `WITH GRANT OPTION` 仍明确拒绝。
- `CREATE/DROP DATABASE` 单库权限检查后空操作；`ALTER ROLE ... RENAME` 迁移角色。
- `create_role` 的注释/数据库/重命名错误消失，剩余 `CREATE SCHEMA`/`ALTER SCHEMA`/
  `REASSIGN OWNED`/`createrole_self_grant` 等。

## 批 20：`to_char` 日期子集与 MAINTAIN

- `to_char(date/time/timestamp, pattern)` 支持常用日期时间 token；数字格式化仍未实现。
- `GRANT/REVOKE ... MAINTAIN` 接受但不持久化。
- `ALTER ROLE` 接受 CONNECTION LIMIT/VALID UNTIL/IN ROLE/ROLE/ADMIN；`RESET SESSION AUTHORIZATION`。
- `create_role` 的 RENAME/CONNECTION LIMIT/RESET 错误消失，剩余 `CREATE SCHEMA`/
  `ALTER SCHEMA`/`REASSIGN OWNED`/`createrole_self_grant` 等。

## 批 21：错误位置与 PG 类型名

- 函数调用/`||` 通过 `Expr::At` 携带字节位置，求值错误输出 `LINE/caret`。
- `length(42)` → `function length(integer) does not exist` + HINT；
  `3 || 4.0` → `operator does not exist: integer || numeric` + HINT。
- 修复 `right(text, 负数)`；`text` 只剩 `to_date` 的 DateStyle 输出与部分边界差异。

## 批 22：`boolean` 整文件通过

- 带类型字面量错误位置指向字符串字面量；显式 CAST 输出列名取声明类型。
- `boolean` 成为第四个整文件通过的上游测试（`comments`、`infinite_recurse`、`dbsize`、`boolean`）。
- `text` 剩余差异集中在 `to_date` 的 DateStyle 输出和少量边界。

## 批 23：VARIADIC 边界

- `concat(VARIADIC NULL)` 返回 NULL；非数组 VARIADIC 返回 `42804`。
- `format` 的语义错误不再带位置（与 PG 一致）。
- `text` 只剩 DateStyle 输出与 bool→text[] 转换差异。

## 批 24：LIMIT 变体

- `LIMIT ALL`、`OFFSET` 在 `LIMIT` 前、`FETCH FIRST n ROWS ONLY` 已支持。
- `FETCH FIRST ... WITH TIES` 明确 `0A000`；表达式 LIMIT/OFFSET 仍未支持。
- `limit` 上游的语法错误减少，剩余主要为表达式 LIMIT 与 `WITH TIES`。

## 批 25：Catalog 反查最小集（A3.1）

- `pg_get_viewdef`、`pg_index_has_property`、`pg_index_column_has_property` 已实现。
- `current_setting`/`has_*_privilege` 仍需会话设置/权限上下文，留 A3.2。
- 兼容性收敛计划见 `docs/ecosystem/pg-compat-gaps.md`。

## 批 26：A3.2 + A5

- `current_setting`、`has_table_privilege`，以及 `has_schema/database/function_privilege` 近似实现。
- `split_part`/`initcap`/`translate`/`regexp_replace`/`regexp_matches` 已实现。
- `strings` 的 `regexp_matches` 缺失已消除，剩余主要是 `&` 位运算与规则差异。

## 批 27：Schema 对象与限定名（A1 部分）

- `CREATE/ALTER/DROP SCHEMA`、`schema.table` 规范名、CASCADE 删除对象。
- 同名表可跨 schema 共存；未知 schema 执行期 `3F000`。
- `search_path` 解析与 schema rename 尚未实现。

## 批 28：CREATE TABLE LIKE 与 to_timestamp

- `CREATE TABLE (LIKE source, ...)` 复制列定义（不含默认值/约束/索引）。
- `to_timestamp(seconds)` / `to_timestamp(text, format)` 已支持。
- 时间列表文档修正：`to_char`/`to_timestamp` 不再列为“不存在”。

## 批 29：EXPLAIN VERBOSE（A8 部分）

- `EXPLAIN (VERBOSE)` 接受并输出基础 `Output:` 行，不再 `0A000`。
- 计划树细节仍简化。

## 批 30：search_path（A1 续）

- `SET search_path` 校验已存在 schema；未限定读/写按 search_path 解析。
- `current_schema` 返回首项；schema rename 仍 `0A000`。

## 批 31：ADD PRIMARY KEY / SET SCHEMA（A2 续）

- 空表 `ADD PRIMARY KEY` 与 `SET SCHEMA` 已支持；非空表明确 `0A000`（需行键重写）。
- `CREATE TABLE LIKE`、Schema/search_path、Catalog 反查、正则函数、EXPLAIN VERBOSE 已落地。

## 批 32：DateStyle

- `SET datestyle` 支持 ISO/Postgres/SQL/German 与 MDY/DMY/YMD，日期输出随会话切换。
- 默认仍 ISO；时区固定 UTC。
- `text` 的 `to_date` 差异在 pg-report harness 默认 DateStyle 下仍存在（expected 为 Postgres）。

## 批 33：A1 schema 收敛

- 规范名：`public`/`main` → 裸名；默认 `search_path = "$user", public`；未知 schema 在 SET 时接受、解析时跳过。
- `ALTER SCHEMA ... RENAME` 迁移行/索引/rowid/注释/授权/触发器/外键/分区/视图/物化视图/序列/类型/函数，并重写 SQL/默认值。
- 非空 `ALTER TABLE ... SET SCHEMA`；`CREATE SCHEMA AUTHORIZATION`；`DROP SCHEMA` 覆盖物化视图/类型/函数。
- `pg_namespace`/`pg_class.relnamespace`/`pg_tables.schemaname`/`information_schema` 反映真实 schema。
- `current_schemas(bool)` 返回 `{...}` 文本表示。
- 单文件复测：`create_schema` 仍为 `a`（多语句/`\gexec` 等 harness 限制）；`schema` 为 `b`（格式差异）；`dependency` 剩余 `REASSIGN/DROP OWNED` 等角色依赖；`guc` 仅剩 `intervalstyle` 等 GUC 白名单。

## 批 34：A2 DDL 迁移

- 非空表 `ADD PRIMARY KEY`：校验 NULL/重复，重写行键，重建索引。
- `DROP CONSTRAINT <pkey>`：重分配 rowid；外键依赖 `RESTRICT`/`CASCADE`。
- `ADD/DROP COLUMN IF [NOT] EXISTS`、`RENAME CONSTRAINT`、`VALIDATE CONSTRAINT`。
- `ALTER COLUMN TYPE ... USING expr`；旧类型解码后转换。
- `CREATE TABLE ... LIKE` 的 `INCLUDING/EXCLUDING` 明确 `0A000`，不再静默忽略。

## 批 35：A2 DDL 扩展

- `ADD COLUMN ... PRIMARY KEY/UNIQUE`：回填后加约束；非空表 PK 无默认值报 `23502`。
- 主键列 `ALTER COLUMN ... TYPE [USING]`：重写主键行键并重建索引。
- `CREATE TABLE ... LIKE ... INCLUDING DEFAULTS/INDEXES`：复制默认值/索引/主键/唯一约束；
  其他选项明确 `0A000`。
- `CHECK`/`FOREIGN KEY ... NOT VALID`：跳过已有行校验，新写入仍检查；
  `VALIDATE CONSTRAINT` 校验已有行并更新 `pg_constraint.convalidated`。
- 表元数据 v11：追加未校验约束名列表，v10 向后解码为全部已校验。

## 批 36：A2 收尾

- `LIKE INCLUDING ALL`：DEFAULTS/CONSTRAINTS/INDEXES/IDENTITY/GENERATED/COMMENTS；
  STATISTICS/STORAGE 无可复制内容；未知选项 `0A000`。
- `DEFERRABLE`/`INITIALLY DEFERRED` 明确 `0A000`；`NOT DEFERRABLE INITIALLY IMMEDIATE` 接受。
- `ATTACH PARTITION` 校验列定义/边界并拒绝越界已有行；`DETACH PARTITION` 保留子表数据。
- tests：`schema_ddl`/`constraint_validity`。

> 深度上限后续按实际栈帧收紧为：查询/函数 16、表达式 32、JSON 512；
> 这是防止 2 MB 线程栈溢出的安全阈值，超限仍返回 `54001`。

## 批 37：A4/A8

- 数字 `to_char`：`9`/`0`/`,`/`.`/`FM`/`S`/`MI`/`PL`/`PR` 常用组合，补位/前导零/千分位/半入。
- `to_date`/`to_timestamp`：`YYYY/MM/DD`、`DD-Mon-YYYY`、`Mon DD, YYYY`、`MM/DD/YYYY` 与时间后缀。
- A8 GUC：`enable_*`、`parallel_*`、`vacuum_cost_*`、`jit*`、`constraint_exclusion` 接受并 `SHOW`，不改变计划。
- EXPLAIN：增加 `Filter`、`Sort Key`、`Group Key`、`Hash Cond`、`Limit` 行。
- 深度上限保持收紧值：查询/函数 16、表达式 32、JSON 512。
