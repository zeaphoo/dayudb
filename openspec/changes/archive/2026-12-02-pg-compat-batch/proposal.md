# Proposal: 上游回归暴露的语法补齐（批 2）

## Why

PG 18.6 report-only 的剩余高频错误集中在：别名列清单、`IS TRUE/FALSE`、
进制字面量、`pg_input_is_valid`、`VACUUM`、`INHERITS`。

## What Changes

- `FROM ... AS x(a, b)`（表/派生表/表函数）：按位置重命名结果列，数量不匹配 `42601`。
- `IS [NOT] TRUE/FALSE/UNKNOWN`。
- 字符串/字面量整数支持 `0b`/`0o`/`0x` 前缀（含 `int2 '0b101'`）。
- `pg_input_is_valid(text, type)` 返回布尔。
- `VACUUM [options] [table]` 接受并作为空操作（Fjall 无 vacuum；文档标注）。
- `CREATE TABLE ... INHERITS` 明确返回 `0A000`（此前报“只支持单条语句”）。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：`VACUUM` 语义为空操作；`INHERITS` 仍不支持但错误更明确。
