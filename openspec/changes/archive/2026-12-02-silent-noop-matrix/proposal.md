# Proposal: 静默无操作矩阵

## Why

1.1/1.2 修掉的是“配置与限定符静默无效”，但同类问题还散落在语法选项里：
`REFRESH MATERIALIZED VIEW CONCURRENTLY`、`DECLARE ... BINARY CURSOR`、`COLLATE`、
`EXPLAIN VERBOSE`、`ANALYZE VERBOSE`、`CREATE SEQUENCE AS <type>`、`PREPARE (types)`、
启动包的 `options`/`replication` 都会被解析器当成可忽略的词——语句成功，但语义没发生，
或者发生的是另一种语义（例如 COLLATE 被忽略导致排序结果不符合预期）。

## What Changes

- 上述选项一律改为明确报错（`0A000`，必要时 `42601`）；不支持的启动参数在握手阶段返回
  `0A000`，非 UTF8 的 `client_encoding` 同样拒绝。
- 保留 `silent-ok` 例外：`DROP FUNCTION f(types)` 的签名列表（dayudb 无函数重载，名字唯一）。
- 新增回归矩阵 `crates/dayudb/tests/silent_noop.rs`：每个入口一条断言。
- 新增 `scripts/check-silent` 静态检查并接入 `scripts/ci`：解析器不得再丢弃这些选项。
- `docs/compatibility.md` 增加 8.8 矩阵表，逐行标注“实现 / 报错”。

## Impact

- 受影响 capability：`sql-core`（新增 1 条 requirement）。
- 兼容性：依赖“写了但没用”的脚本会开始收到错误；这是有意的。
- 维护：新增选项时必须同时给矩阵行与测试，静态检查会拦截被丢弃的 `eat_word`。
