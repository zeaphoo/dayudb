# Proposal: 部分索引

## Why

`CREATE INDEX ... WHERE` 目前返回 `42601`。部分索引在 ORM/大表里很常见
（只索引未删除行、只索引活跃任务），也是唯一能表达“局部唯一”的手段。

## What Changes

- `CREATE [UNIQUE] INDEX ... WHERE <predicate>`：谓词随索引元数据保存。
- 写入维护：谓词为假的行不写索引项；更新跨谓词边界时自动增删条目。
- `UNIQUE` 部分索引只约束命中谓词的行。
- 规划器保守使用：查询过滤条件里存在与索引谓词**结构相同**的合取项时才考虑该索引。
- `pg_index.indpred` 输出谓词文本。
- 索引元数据版本 1 → 2（带谓词），v1 解码为 `predicate = None`。

## Impact

- 受影响 capability：`secondary-indexes`。
- 兼容性：新增语法；旧索引照常可读。
- 顺带修正：顺序扫描成本按整表行数估算（此前按过滤后行数，导致小表永远选 SeqScan）。
