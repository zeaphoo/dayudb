# PostgreSQL 源码里可用的兼容测试与标准

对象：`/home/ubuntu/workspace/postgres`（PostgreSQL `master`，20devel，2026-11）。
许可证：**PostgreSQL License**（与 dayudb 的 MIT/Apache 兼容；复制测试语料时保留 COPYRIGHT 声明）。

> 建议：不要把 `master` 的 expected 直接当门禁——本机 `psql`/`pg_regress` 是 18.6，
> 期望输出要匹配 **REL_18_6** 源码树（或直接使用与 psql 同版本的 tarball + sha256）。

## 1. 可直接跑的测试

### 1.1 pg_regress SQL 回归（245 个 `sql/*.sql`）

- 位置：`src/test/regress/{sql,expected}`, `parallel_schedule`, `serial_schedule`
- 驱动：`pg_regress --use-existing`（dayudb 的 `scripts/pg-regress` 已在用）
- 已安装工具：`/usr/lib/postgresql/18/lib/pgxs/src/test/regress/pg_regress`

```bash
PG_SRC=/home/ubuntu/workspace/postgres          # 建议换成 REL_18_6
PG_BIN=/usr/lib/postgresql/18/bin
PORT=7891
scripts/pg-regress --upstream ...               # 待实现：见 §4
# 手工：
/usr/lib/postgresql/18/lib/pgxs/src/test/regress/pg_regress \
  --use-existing --host=127.0.0.1 --port=$PORT --user=test --dbname=test \
  --bindir=$PG_BIN \
  --inputdir=$PG_SRC/src/test/regress \
  --expecteddir=$PG_SRC/src/test/regress/expected \
  --schedule=tests/pg_regress/upstream.schedule
```

注意：
- 全量 schedule 会跑 `rangetypes`/`rowtypes`/`groupingsets`/`partition*` 等 dayudb 明确不支持的特性，
  应维护一份「支持面子集」schedule，其余只做统计（通过/失败/`0A000`）。
- `expected/*.out` 依赖 PG 版本与 psql 输出格式；先做 **diff 报告**，不要把首轮结果当硬门禁。
- 覆盖价值最高的文件：`boolean`/`char`/`varchar`/`text`/`int2`/`int4`/`int8`/`float4`/`float8`/
  `numeric`/`date`/`time`/`timestamp`/`timestamptz`/`interval`/`uuid`/`jsonb`/`with`/
  `insert`/`insert_conflict`/`update`/`delete`/`returning`/`transactions`/`portals`/
  `prepare`/`copy`/`sequence`/`identity`/`indexing`/`constraints`/`foreign_key`/
  `triggers`/`rowsecurity`/`privileges`/`merge`。

### 1.2 PostgreSQL isolation suite（144 个 spec）

- 位置：`src/test/isolation/{specs,expected}`, `isolation_schedule`
- 驱动：`pg_isolation_regress`（pg_regress 的并发版，内部用 `isolationtester` + libpq）
- 已安装：`/usr/lib/postgresql/18/lib/pgxs/src/test/isolation/pg_isolation_regress`

```bash
$PGISO --use-existing --host=127.0.0.1 --port=$PORT --user=test --dbname=test \
  deadlock-simple deadlock-soft fk-contention lock-update-delete \
  eval-plan-qual tuplelock-update
```

适用面：`lock-*`、`fk-*`、`deadlock-*`、`tuplelock-*`、`eval-plan-qual*` 与 dayudb 的
`READ COMMITTED` 行为最贴近；`serializable-*` 全部不适用（冻结 `SERIALIZABLE`）。
这是验证 `SKIP LOCKED`/`LOCK TABLE`/唯一约束并发语义的最佳现成语料。

### 1.3 扩展查询 / pipeline（`src/test/modules/libpq_pipeline`）

- 程序：`libpq_pipeline <testname> [conninfo]`，测试列表用 `libpq_pipeline tests`
- 覆盖：pipeline 模式、`Parse`/`Bind`/`Execute` 批量、prepared、COPY、错误恢复、Notice
- 这是最贴近 dayudb 协议层的现成 conformance 测试

```bash
make -C $PG_SRC/src/test/modules/libpq_pipeline     # 需要已 configure 的 PG 源码树
$PG_SRC/src/test/modules/libpq_pipeline/libpq_pipeline \
  tests "host=127.0.0.1 port=$PORT user=test dbname=test"
```

已知阻塞：测试 SQL 用 `CREATE UNLOGGED TABLE`（dayudb 返回 `42601`）和 `serial`；
需要一份带 `UNLOGGED` 移除的副本（放在 `tests/pg_regress/libpq_pipeline/`，保留 PG 版权头）。

### 1.4 客户端侧 TAP 测试（按需裁剪）

| 测试 | 位置 | 用途 |
| --- | --- | --- |
| 取消查询 | `src/bin/psql/t/020_cancel.pl` | `CancelRequest`/SIGINT 语义（5.3 的验收） |
| psql 基础 | `src/bin/psql/t/001_basic.pl` | 元命令与输出格式 |
| TLS | `src/test/ssl/t/001_ssltests.pl` 等 | TLS/SNI/客户端证书 |
| 认证 | `src/test/authentication/t/001_password.pl` 等 | SCRAM/password |

TAP 通过 `PostgreSQL::Test::Cluster` **自己 initdb/启动**，不能直接指向外部服务器；
需要改写成 `--use-existing` 风格或手工脚本。优先做 020_cancel 与 001_ssltests 的裁剪版。

### 1.5 不适用

`src/test/{recovery,subscription,kerberos,ldap,icu,locale,mb}`、`contrib/*`：
依赖 PITR/逻辑复制/Kerberos/LDAP/扩展，均不在 dayudb 支持面内。

## 2. 可机读的“标准”定义

| 文件 | 用途 | dayudb 对应 |
| --- | --- | --- |
| `doc/src/sgml/protocol.sgml`（7997 行） | **线协议规范**：消息格式、Simple/Extended Query、COPY、Cancel、错误字段 | `openspec/specs/pgwire-protocol`、`dayudb-server` |
| `src/backend/utils/errcodes.txt` | 完整 SQLSTATE 注册表（错误/警告/成功、类别名） | 可生成“SQLSTATE 白名单”检查所有 `Error::sql("…")` |
| `src/backend/utils/misc/guc_parameters.dat` | **GUC 元数据**：name/type/context/flags/units/min/max/enum | 可直接核对 `settings.rs` 白名单；`GUC_REPORT` 决定 `ParameterStatus` |
| `src/backend/catalog/system_views.sql` | `pg_stat_activity` 等系统视图的**完整列定义** | `catalog_views.rs` 的列集合 |
| `src/backend/catalog/information_schema.sql` | `information_schema` 标准列 | `information_schema.columns` 等 |
| `src/include/catalog/pg_type.dat` | OID/typlen/typbyval/typalign/typstorage | `declared_oid`/`declared_size` 的权威来源 |
| `src/include/catalog/pg_proc.dat` | 内建函数签名（含 `provolatile`/`proisstrict`） | 函数面扩张时的对照表 |
| `src/backend/utils/adt/format_type.c` | `format_type` 精确行为 | `catalog_views::format_type` |
| `doc/src/sgml/ref/copy.sgml` | COPY 文本/CSV 语法与转义 | 6.5 `COPY CSV` |
| `src/backend/tcop/postgres.c` | 协议状态机、ReadyForQuery、错误恢复、隐式事务 | `dayudb-server` 的状态机 |
| `src/backend/tcop/pquery.c`, `commands/portalcmds.c` | portal/`max_rows`/`DECLARE CURSOR` 生命周期 | `Portal`/`Cursor` |
| `src/backend/utils/error/elog.c` | `ErrorResponse` 字段顺序、`P` 的字符位置换算 | 1.5 错误字段 |
| `src/backend/utils/misc/guc.c`, `commands/variable.c` | `SET`/`SET LOCAL`/`RESET` 语义、`GUC_REPORT` 上报 | 1.1 `SET` 白名单 |

### 2.1 马上能验证出的差异（示例）

1. **`GUC_REPORT` 上报**：PG 对 15 个 GUC（`application_name`、`client_encoding`、`DateStyle`、
   `TimeZone`、`search_path`、`standard_conforming_strings`、`session_authorization`、
   `IntervalStyle`、`scram_iterations`、`integer_datetimes`、`server_version` 等）在 `SET` 后
   发送 `ParameterStatus`；dayudb 只在握手时发送。可由 libpq 客户端缓存值观察到。
2. **`SHOW ALL` / `RESET ALL` 的排除规则**：`GUC_NO_SHOW_ALL`/`GUC_NO_RESET_ALL`
   （如 `is_superuser`、`session_authorization`）。
3. **`NOTICE`**：PG 的 `DROP ... IF EXISTS` 未命中、`SET LOCAL` 事务外等会发 `NoticeResponse`；
   dayudb 目前静默成功或直接报错。
4. **`P` 位置**：PG 用字符位置（`pg_mbstrlen_with_len`），dayudb 已在 1.5 对齐。
5. **pipeline 错误恢复**：libpq_pipeline 会检验 `Sync` 前的错误丢弃与事务状态。

## 3. 建议的接入顺序

1. **`scripts/pg-regress --upstream`**：固定 `PG_SRC` 与 sha256（REL_18_6），维护
   `tests/pg_regress/upstream.schedule`（支持面子集），产出 JSON/Markdown 通过率报告；
   不作为 CI 硬门禁，作为每周基线。
2. **`scripts/pg-isolation`**：同上，先跑 `lock-*`/`fk-*`/`deadlock-*` 10–20 个 spec。
3. **`scripts/libpq-pipeline`**：编译 PG 的 `libpq_pipeline`，用一份去掉 `UNLOGGED` 的测试副本
   对 dayudb 跑，覆盖扩展协议。
4. **SQLSTATE 校验**：用 `errcodes.txt` 生成集合，扫 dayudb 源码里所有 5 位 SQLSTATE 字面量，
   发现未注册/拼错的码即失败（成本极低，收益高）。
5. **GUC 对照**：用 `guc_parameters.dat` 生成对照表，检查 `settings.rs` 的
   实现/只读/不支持分类是否与 PG 的 `context`/`GUC_NO_SHOW_ALL` 自洽。

## 4. 与 dayudb 现状的衔接

- `scripts/pg-regress` 已有 `--use-existing` 骨架与 `tests/pg_regress/dayudb_basic.sql`；
  只需增加 `--upstream` 模式与 schedule，不需要新的运行时依赖。
- `scripts/compat` 已覆盖真实客户端；`pg_regress`/isolation 补的是**SQL 语义与并发语义**。
- 所有语料来自 PostgreSQL 上游，不涉及 pgrust 的 AGPL 代码。

## 5. 为什么首轮是“40 左右”，而不是 245 全跑

245 个回归文件不是等价单元，先算三个数：

| 口径 | 数量 | 说明 |
| --- | --- | --- |
| 上游回归文件总数 | 245 | `src/test/regress/sql/*.sql` |
| 与 dayudb 支持面有交集的 | ≈65 | 去掉 range/rowtype/数组列/几何/网络类型/分区/窗口/groupingsets/索引 AM 内部/目录 sanity/psql/编码转换等明确冻结项 |
| 首轮高信噪比子集 | ≈40–45 | 再去掉依赖 PG 内部目录、依赖 expected 输出格式、以及需要大量裁剪的文件 |

首轮 40 量级的理由：

1. **依赖闭包**：`test_setup` 建 `onek`/`tenk1`/`tenk2` 等基础表，`create_index`、`create_type`、
   `create_table` 是很多文件的先决条件；第一波必须带上这些“准备”文件，不能只挑业务测试。
2. **可审性**：每个文件 100–1000 行，首轮 diff 要人工分类（预期不支持 / 真 bug / 输出格式差异）；
   40–60 个文件是一次评审能看完的上限。
3. **信号 vs 噪声**：跑 245 个的话，大部分失败只是“我们又确认了一次不支持 X”，会把真 bug 埋掉。
4. **门禁数量应由结果决定**：正确流程是先全量 **report-only** 跑一遍，把失败分成三类——
   (a) 明确不支持（预期）、(b) 语义/行为 bug（要修）、(c) 输出格式/PG 版本差异（过滤）——
   然后把 (b) 固化成门禁。最终门禁大概率是 80–120 个文件的“部分通过”，而不是 245 全绿。

首轮建议清单（约 45 个，按能力分组）：

- 准备：`test_setup`、`create_index`、`create_type`、`create_table`、`create_function_sql`
- 类型/表达式：`boolean`、`char`、`varchar`、`text`、`int2`、`int4`、`int8`、`float4`、`float8`、
  `numeric`、`date`、`time`、`timestamp`、`timestamptz`、`interval`、`uuid`、`enum`、`domain`、
  `oid`、`name`、`strings`、`numerology`、`case`
- 查询：`select`、`select_distinct`、`select_having`、`select_implicit`、`select_views`、
  `aggregates`、`join`、`subselect`、`union`、`limit`、`with`
- DML：`insert`、`insert_conflict`、`update`、`delete`、`returning`、`copy`、`copyselect`
- 事务/游标：`transactions`、`mvcc`、`prepare`、`portals`、`portals_p2`
- 序列/身份/DDL：`sequence`、`identity`、`alter_table`、`alter_column_type`、`constraints`、
  `foreign_key`、`triggers`、`rowsecurity`、`privileges`、`indexing`、`predicate`、`matview`、
  `merge`、`explain`

这些文件里仍会有个别语句落在冻结项（例如 `transactions` 里的 `SERIALIZABLE`、`matview` 的
`REFRESH ... CONCURRENTLY`），首轮按语句级 diff 剔除，不把整个文件判死。
