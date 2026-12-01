# 存储格式

## 数据目录

```
<path>/
├── data/            # Fjall 的 LSM 文件与 journal
└── lock             # Fjall lockfile（进程独占）
```

Fjall 版本精确 pin 为 `=3.1.13`，升级需通过完整回归与崩溃测试。

## Keyspace 与 key 布局

M0 只有一个 keyspace `data`，所有数据通过 key 前缀分区：

```
/ns/main/db/main/!cat/tb/{table}                 表定义
/ns/main/db/main/tb/{table}/id/{encoded_pk}      行
```

- `/ns/{ns}/db/{db}` 层级保留给 M1 的多库/模式，M0 固定为 `main/main`。
- 表名在 key 中使用解析后的形式：未加引号的标识符折叠为小写。
- `encoded_pk` 由主键列按顺序做有序编码后拼接；主键不允许 NULL。

## 有序 key 编码

| 类型 | 编码 |
| --- | --- |
| NULL | 标记 `0x01` |
| BIGINT | 标记 `0x02` + `(v as u64) ^ 2^63` 的大端 8 字节 |
| DOUBLE | 标记 `0x03` + 浮点位模式变换后的 8 字节 |
| TEXT | 标记 `0x04` + UTF-8 字节，`0x00` 转义为 `0x00 0xff`，结尾 `0x00 0x00` |
| BOOLEAN | 标记 `0x05` + `0x00`/`0x01` |

字节序与逻辑序一致：负数 < 0 < 正数；NULL 排最前；文本按 UTF-8 字节序。
复合 key 逐段拼接，每段自带类型标记。

## Revisioned value

```
magic "DY" (2B) | type_tag (1B) | version (u16 BE) | payload
```

- 读取时校验 magic、类型标记与版本；未知类型/版本返回损坏错误，不尝试猜测。
- 只保证向后兼容（新代码读旧数据）；旧代码读新数据必须显式报错。
- M0 的 type_tag：`1` = 表元数据，`2` = 行数据。

### 表元数据 payload

```
u16 name_len | name
u16 column_count
  每列: u16 name_len | name | u8 type_tag | u8 flags(bit0 NOT NULL, bit1 UNIQUE)
u16 pk_count
  每个: u16 name_len | name
```

### 行 payload

```
u32 cell_count
  每列: u8 present(0=NULL,1=值)
        非 NULL: u32 len | cell bytes
```

cell bytes 自带类型标记：

| 类型 | 标记 | 负载 |
| --- | --- | --- |
| BIGINT | `1` | 8 字节大端 |
| DOUBLE | `2` | 8 字节 `to_bits` 大端 |
| TEXT | `3` | UTF-8 字节 |
| BOOLEAN | `4` | 1 字节 |

解码时类型标记必须与 schema 一致，否则报错，不做隐式转换。

## 持久化语义

- `Durability::Sync`（默认）：提交后 `persist(SyncAll)`，已提交事务掉电不丢。
- `Durability::Buffered`：只写 journal 缓冲，性能优先。
- 崩溃恢复由 Fjall journal 完成；dayudb 只验证对外语义。
- 测试钩子：设置 `DAYUDB_CRASH_AFTER_COMMIT=1` 会在提交并持久化后 `abort()`，
  用于验证「已提交即可恢复」。

## 演进规则

1. 新增字段只能追加到 payload 尾部，并提升 version。
2. 旧 version 的解码分支至少保留一个大版本。
3. 不依赖 Rust 结构体布局、`serde` 默认编码或字段顺序。
4. 任何格式变更都必须附带旧数据样本与 round-trip 测试。

## M1 增量

### 新类型与 cell 标记

| 类型 | cell tag | 负载 |
| --- | --- | --- |
| NUMERIC(p,s) | `5` | 十进制文本（保留标度） |
| DATE | `6` | i32 天数（1970-01-01 起） |
| TIME | `7` | i64 微秒（当日） |
| TIMESTAMP | `8` | i64 微秒（epoch 起，可负） |
| TIMESTAMPTZ | `9` | i64 UTC 微秒 |
| INTERVAL | `10` | i32 months + i32 days + i64 micros |
| BYTEA | `11` | 原始字节 |

日期时间的 key 编码：天数/微秒先按 `u32`/`u64` 符号位翻转，再大端。
`NUMERIC` 的 key 编码为 `sign(0/1/2) | adjusted_exponent(符号位翻转) | 数字(1..10) | 0x00`：
负数整体取反，零单独编码，保证字节序等于数值序。

### 索引 key

```
/ns/main/db/main/ix/{index}/v/{encoded_values}{encoded_pk}
```

- `encoded_values` 按索引列顺序拼接；`DESC` 列对**该列的编码字节**逐位取反。
- `encoded_pk` 追加在末尾保证唯一；索引条目的 value 存放编码后的 pk，用于回表。
- 唯一索引复用同一布局，唯一性通过 `index_values_prefix` 前缀扫描判定；
  含 NULL 的索引列组合不参与唯一性判断。
- `DROP TABLE` 会删除该表所有索引的条目与元数据。

### Catalog 版本

表元数据使用 `TABLE_TYPE=1, version=2`，在 M0 字段之后追加：

```
u16 unique_count
  每条: u16 name_len | name | u16 col_count | (u16 name_len | name)*
u16 check_count
  每条: u16 name_len | name | u16 expr_len | expr
```

version=1（M0）仍可解码：列 flags 的 bit1 表示单列 UNIQUE，会转换为 `{table}_{column}_key`。
索引元数据（v2 起含部分索引谓词）为 `INDEX_TYPE=3, version=1`。

## M2 增量

- 表元数据 `TABLE_TYPE=1, version=3`：在 v2 之后追加列默认值：
  `u16 count | (u16 column_index | u16 expr_len | expr)*`。v1/v2 仍可解码（默认值为空）。
- 视图元数据 `VIEW_TYPE=4, version=1`：名称、列别名、定义 SQL。
- 序列状态存于 `/ns/main/db/main/!seq/{name}`，`SEQUENCE_TYPE=5`：
  名称、start、increment、min、max、cycle、called、current。
- 序列更新使用独立事务提交，不受外层事务回滚影响。

## M3 增量

统计信息存于 `/ns/main/db/main/!cat/st/{table}`，`STATS_TYPE=6, version=1`：

```
u64 row_count(f64 bits) | u64 total_bytes(f64 bits) | u16 column_count
  每列: u64 null_frac | u64 distinct | u64 avg_width
        (u8 has_min + u32 len + bytes)?
        (u8 has_max + u32 len + bytes)?
```

min/max 使用行编码的 cell 字节（含类型标记），按对应列类型解码。
统计信息缺失时优化器使用默认估算，不报错。

## 声明类型增量（`TABLE_TYPE=1, version=9`）

v8 之后在 payload 尾部追加列级声明类型：

```
u16 count
  每条: u16 column_index | str declared_type | i32 typmod(BE)
```

- 存储仍使用规范类型（cell tag 与 key 编码不变）；声明类型只用于 `pg_attribute` /
  `information_schema` / `\d`。
- v1–v8 解码时回退到规范类型的默认名（`int8`/`float8`/`text` …）与默认 typmod。
- `typmod` 规则：`varchar(n)`/`bpchar(n)` 为 `n+4`，`numeric(p,s)` 为 `((p<<16)|s)+4`，
  `timestamp(p)`/`time(p)` 为 `p`，其余 `-1`。

## CSN 水位

`/ns/main/db/main/!cat/meta/csn` 保存 8 字节大端 CSN 水位。`prune_changes` 在删除日志前写入
当前最大 CSN；`max_csn` 同时读取该水位与日志尾部，二者取最大，保证清理 + 重启后 CSN 不复用。

## 审计日志

```
/ns/main/db/main/!audit/{ts_micros:016x}/{seq:016x}   审计事件（revisioned, type_tag=15, version=1）
/ns/main/db/main/!cat/meta/audit_head                 链头：最后一条事件的 SHA-256（32B）
/ns/main/db/main/!cat/meta/audit_anchor               清理锚点：最后一个被删事件的 SHA-256
```

- 事件 payload：时间、用户、pid、数据库、client/application（可选）、动作类别、语句、
  SQLSTATE（可选）、影响行数、耗时、CSN、`prev_hash`、`hash`。
- 哈希输入包含 `prev_hash` 与全部业务字段；任何字段被改动都会导致 `--verify-audit` 失败。
- 清理只删除时间下界之前的事件，并把最后一条被删事件的哈希写入锚点；清理后链仍可校验。
- 审计事件不进 `!chg/` 变更日志（`append_changes` 跳过 `!audit/` 与两个元数据键）。

## 物理快照与变更文件

KV 级物理快照（`--physical-backup` / `BACKUP SNAPSHOT TO`）：

```
magic "DYSNAP01"(8) | version u16 | base_csn u64 | reserved u16
条目: 0x00 | key_len u32 | key | value_len u32 | value
尾部: 0xFF | "DYSNAPEND"(9) | count u64 | sha256(32)
```

变更导出（`--export-changes`）：

```
magic "DYCHG001"(8) | version u16 | since_csn u64 | to_csn u64
条目: 0x00 | csn u64 | seq u16 | has_value u8 | key_len u32 | key | value_len u32 | value
尾部: 0xFF | "DYCHGEND"(8) | count u64 | sha256(32)
```

- 全部大端；SHA-256 覆盖条目区（不含头/尾），尾部记录条数与校验和。
- 快照是**读快照上的完整 KV 集合**，包含 Catalog、行、索引、序列、变更日志与 CSN 水位。
- 重放变更时会补齐 `!chg/` 条目并推进 `!cat/meta/csn`，避免恢复后 CSN 回退。

## Schema

Schema 元数据存放在 `!cat/sc/<name>`（name、owner）；`public`/`main` 为内建 schema。
带 schema 的对象名以 `schema.table` 形式进入 catalog/行前缀；`public`/`main` 规范化为
裸名，`main` 仅作读兼容别名。

### Schema rename 的键迁移

`ALTER SCHEMA ... RENAME` 在单个写事务内按前缀搬移：

| 数据 | 键 |
| --- | --- |
| 表元数据 | `!cat/tb/<schema.table>` |
| 行 | `!tb/<schema.table>/id/...` |
| 索引元数据/数据 | `!cat/ix/<schema.index>`、`!ix/<schema.index>/v/...` |
| 无主键计数器 | `!cat/rid/<schema.table>` |
| 分区键/子表 | `!cat/pk/<table>`、`!cat/pt/<child>`（child/parent 同步改名） |
| 统计 | `!cat/st/<table>`（值不内嵌表名） |
| 注释 | `!cat/cmt/<kind>:<name>`（`table:`/`column:` 等前缀） |
| 授权/触发器 | `!cat/gr/...`、`!cat/tg/...` |
| 序列 | `!seq/<schema.seq>` |
| 视图/物化视图 | `!cat/vw/...`、`!cat/mv/...`、`mv/<name>/r/...` |
| 类型/域/函数 | `!cat/en/...`、`!cat/dm/...`、`!cat/fn/...` |

搬移是 O(rows)；失败时事务回滚。视图 SQL、列默认值、CHECK 表达式中的 schema
限定名用 token 级重写，避免误改字符串/注释。

### 主键变更的行键

`ALTER TABLE ... ADD PRIMARY KEY` 会把无主键表的 rowid 行键改写为编码后的主键，
删除 `!cat/rid/<table>`，并重建全部索引数据。
`DROP CONSTRAINT <pkey>` 反向重分配 rowid：逐行生成新行键、写回
`!cat/rid/<table>`，再重建索引。两者都在单事务内完成；旧行键先删除再写入，
避免新旧键空间重叠时覆盖。

## 注释

对象注释存放在 `!cat/cmt/<kind>:<name>`（UTF-8 文本），`kind` 为 `role`/`table`/`column` 等；
空串或 `NULL` 删除键。注释不参与 CSN 之外的额外版本管理。

## 无主键表的行键

- 有主键：`row_prefix(table) + encode_key(主键列...)`
- 无主键：`row_prefix(table) + encode_key([rowid])`，rowid 为表内单调 `i64`
- 计数器：`!cat/rid/<table>` → 已分配最大值（i64 大端），与行同事务提交
- 分区表的父表不存行、也没有计数器；每个无主键子表各自维护 `!cat/rid/<child>`
- 计数器属于普通 Catalog KV：物理快照与变更日志原样导出/重放；逻辑 dump 不导出计数器，
  restore 时从 0 重新分配，避免与已恢复行冲突
- 索引项后缀使用同一种“行键后缀”，不区分主键/rowid


## 表元数据版本 11

表元数据从 v10 升级到 v11：在原有字段后追加两个“未校验约束名”列表
（CHECK、FOREIGN KEY），`NOT VALID` 的约束名会被记录；旧 v10 数据解码时所有约束
默认视为已校验。v11 之前字段布局不变。
