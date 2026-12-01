# Proposal: CREATE TABLE AS、文本字面量隐式转换与 varchar 尾随空格

## Why

无主键表落地后，`test_setup` 继续暴露三个通用语义缺口：

- `CREATE TABLE onek2 AS SELECT * FROM onek`（CTAS）→ `42601`；
- `INSERT INTO float8_tbl VALUES ('123')`：文本字面量不能隐式转数值（`42804`）；
- `varchar(4)` 接收 `'abcd    '` 报 `22001`（PG 会截断多余空格）；
- `+4567890123456789` 一元加号 → `42601`。

## What Changes

- `CREATE TABLE [IF NOT EXISTS] name AS SELECT ...`：按查询结果列建表并插入数据；
  无主键表（rowid）复用同一路径。
- 写入时文本字面量按目标类型隐式解析：`BIGINT`/`DOUBLE`/`NUMERIC`（日期/时间/布尔已有）。
- `VARCHAR(n)`/`CHAR(n)` 超长部分全是空格时截断（PG 语义）；否则仍 `22001`。
- 一元 `+` 接受并原样返回。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：减少 `42804`，更接近 PG 的 unknown-literal 行为；CTAS 生成无主键表。
