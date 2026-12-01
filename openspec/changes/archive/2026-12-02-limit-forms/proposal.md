# Proposal: LIMIT/OFFSET 变体

## Why

上游 `limit` 使用 `LIMIT ALL`、`OFFSET` 在 `LIMIT` 前、`FETCH FIRST ... ROWS ONLY`；
此前解析器只接受固定顺序的整数 `LIMIT`/`OFFSET`。

## What Changes

- 允许 `LIMIT ALL`（等价无限制）；
- `OFFSET` 与 `LIMIT` 任意顺序；
- `FETCH FIRST n ROW[S] ONLY`；
- `FETCH FIRST ... WITH TIES` 明确 `0A000`；
- 表达式 LIMIT/OFFSET 仍未支持。

## Impact

- 受影响 capability：`sql-core`。
