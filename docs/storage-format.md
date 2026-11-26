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
索引元数据为 `INDEX_TYPE=3, version=1`。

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
