# Proposal: DateStyle 输出（A4 续）

## Why

`DateStyle` 之前只接受 ISO；ORM/报表需要 `Postgres`/`SQL`/`German` 输出。

## What Changes

- `SET datestyle` 接受 `ISO`/`Postgres`/`SQL`/`German` + `MDY/DMY/YMD`；
- 日期/时间戳输出按会话 DateStyle 格式化（thread-local 样式，Session 每语句同步）；
- 默认仍 `ISO, MDY`。

## Impact

- 受影响 capability：`sql-core`。
- 时区仍固定 UTC；`timestamptz` 不输出偏移。
