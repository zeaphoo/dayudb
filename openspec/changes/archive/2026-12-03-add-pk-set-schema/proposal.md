# Proposal: ADD PRIMARY KEY / SET SCHEMA（A2 续）

## Why

ORM 初始迁移常用 `ALTER TABLE ... ADD PRIMARY KEY` 与 `SET SCHEMA`；此前直接 `0A000`。

## What Changes

- 空表 `ALTER TABLE ... ADD PRIMARY KEY (cols)`：设置主键、列 NOT NULL、删除 rowid 计数器；
- 空表 `ALTER TABLE ... SET SCHEMA s`：迁移表名与索引元数据；
- 非空表的上述操作明确 `0A000`（需要重写行键/索引，留后续设计）。

## Impact

- 受影响 capability：`sql-core`。
