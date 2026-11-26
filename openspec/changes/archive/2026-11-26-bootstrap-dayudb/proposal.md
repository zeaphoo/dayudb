# Proposal: bootstrap-dayudb

## Why

dayudb 目前只有 `PLAN.md`，没有可运行代码，也没有被规格约束的行为边界。需要先交付一个最小但真实的内核闭环：
嵌入式打开数据目录、执行最小 DDL/DML、事务提交、重启与 kill -9 后数据仍可恢复。
它同时验证三件事：Fjall 作为唯一存储后端的可行性、revisioned 磁盘格式、以及 SQL 层与存储层的 trait 边界。
缺了这一步，后续 M1–M7 的所有能力都建在未经验证的假设上。

## What Changes

- 建立 Cargo workspace 与依赖方向约束：`encoding → storage(trait) → storage-fjall → catalog → sql → cli`。
- 实现 `dayudb-encoding`：有序 key 编码（整数/字符串/NULL）与 revisioned value 编码（magic + type_tag + version + payload）。
- 定义 `Engine` / `Transaction` trait，并提供 Fjall 适配器（生产）与内存实现（仅测试）。
- 实现 Catalog 自举：表、列、主键元数据以 KV 记录存储，与用户数据走同一事务。
- 实现最小 SQL 闭环：`CREATE TABLE` / `DROP TABLE` / `INSERT` / `SELECT`（含 `WHERE`、`ORDER BY`、`LIMIT`）/
  `UPDATE` / `DELETE`，只支持单语句、无 join、无聚合、无子查询。
- 提供嵌入式 Rust API：`Database::open`、`connect`、`transaction`，以及 CLI REPL 与 `-c` 非交互执行。
- 建立崩溃恢复与兼容性测试：kill -9 后已提交事务可恢复、旧版本编码可解码、数据目录独占锁。
- 明确不做：pgwire 服务端、优化器、统计信息、join/聚合/子查询、隔离级别扩展、分布式与复制。

## Capabilities

### New Capabilities

- `storage-engine`：存储后端契约与持久化语义——key 布局、revisioned 编码、事务原子性、崩溃恢复、目录独占锁。
- `sql-core`：最小 SQL 语法与执行行为——DDL/DML、类型与 NULL 语义、排序与限制、错误码。
- `embedded-api`：嵌入式 Rust 使用契约——打开/关闭、会话、事务、预处理参数绑定、句柄并发安全。
- `cli-shell`：命令行与 REPL 行为——非交互执行、交互模式、输出格式、退出码。

### Modified Capabilities

无。项目此前没有已归档的能力规格。

## Impact

- 新增目录：`crates/dayudb-{encoding,storage,storage-fjall,catalog,sql,cli}`、`tests/`、`docs/`。
- 新增依赖：fjall =3.1.13、thiserror、tracing、clap、rustyline、tempfile（dev）、proptest（dev）。
- 磁盘格式：`magic("DY") | type_tag | version | payload` + 结构化 key 前缀；M0 起即纳入兼容性测试。
- 单机、单进程打开；嵌入式与未来的服务端共用同一内核，本 change 不引入网络与 async 运行时。
- 性能不作承诺；M0 只要求正确性与可恢复性，基准测试从 M1 起建立。
