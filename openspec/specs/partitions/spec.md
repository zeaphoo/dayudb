# partitions Specification

## Purpose
定义 RANGE/LIST 分区表的 DDL、插入路由、父表并集读取、TRUNCATE/DROP 连带处理，以及分区元数据的呈现。

## Requirements

### Requirement: 分区定义

服务器 SHALL 支持 `CREATE TABLE name (...) PARTITION BY RANGE (col)` 与 `PARTITION BY LIST (col)`，
以及 `CREATE TABLE child PARTITION OF parent FOR VALUES FROM (x) TO (y)`（RANGE，下界含、上界不含）
与 `FOR VALUES IN (v1, ...)`（LIST）。边界的类型 MUST 与父表分区方式一致，否则 MUST 返回 `42601`。
父表不存在 MUST 返回 `42P01`。

#### Scenario: 创建 RANGE 分区

- **WHEN** 父表按 `bucket` 做 RANGE 分区，并创建 `[0, 100)` 与 `[100, 200)` 两个子分区
- **THEN** 两个子表出现且结构继承父表

### Requirement: 插入路由

向分区父表插入时 MUST 按分区键选择匹配的子分区；没有匹配分区 MUST 返回 `23514` 且不写入任何行。
直接向子分区插入时 MUST 用边界 `CHECK` 校验，越界 MUST 返回 `23514`。

#### Scenario: 路由

- **WHEN** 向父表插入 `bucket = 150` 的行
- **THEN** 行出现在 `[100, 200)` 子分区中

#### Scenario: 越界

- **WHEN** 插入 `bucket = 500` 而没有任何分区覆盖该值
- **THEN** 返回 SQLSTATE `23514`

### Requirement: 分区读取与维护

查询父表 MUST 返回所有子分区的并集；查询子分区 MUST 只返回该分区的行。
`TRUNCATE parent` MUST 清空所有子分区。`DROP TABLE parent` 在存在子分区时 MUST 返回 `2BP01`，
指定 `CASCADE` 时 MUST 连带删除子分区。

#### Scenario: 父表读取

- **WHEN** 两个子分区各有数据，查询父表
- **THEN** 返回两个分区的全部行

### Requirement: 分区元数据与备份

`pg_class` MUST 为分区父表输出 `relkind='p'`，为子分区输出 `relispartition=true` 与非空 `relpartbound`，
`pg_inherits` MUST 输出 `(子表, 父表)` 行。逻辑备份 MUST 导出 `PARTITION BY` 与
`PARTITION OF ... FOR VALUES ...`，且 MUST NOT 重复导出子分区数据。

#### Scenario: 备份还原

- **WHEN** 含 RANGE 分区的库被 dump 后 restore 到空库
- **THEN** 分区结构、数据与路由行为保持一致
