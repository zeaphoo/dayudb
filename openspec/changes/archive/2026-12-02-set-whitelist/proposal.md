# Proposal: SET 白名单与生效语义

## Why

当前 `SET` 是“写进 HashMap 就成功”：任意参数名都接受，`SHOW` 会回显，但除了
`application_name`（审计用）与 `search_path`（`SHOW` 用）之外没有任何读取点。
迁移脚本与连接池执行 `SET statement_timeout = '30s'`、`SET synchronous_commit = off`
都会“成功”，但行为完全不变——这是比“不支持”更危险的失败模式：用户以为配置生效了。

路线图阶段 1 的可信语义第一条（`openspec/changes/2026-12-01-roadmap/tasks.md` 1.1）要求：
`SET` 的每个参数要么真正实现，要么明确报错。

## What Changes

- 新增参数白名单，分四类：**实现**、**接受并存储**、**只读**、**不支持**。
  - 实现：`synchronous_commit`（接提交持久性）、`statement_timeout`（语句超时中断）。
  - 接受并存储：`application_name`、`client_encoding`（仅 UTF8）、`DateStyle`（仅 ISO）、
    `TimeZone`（仅 UTC）、`extra_float_digits`、`standard_conforming_strings`（仅 on）、
    `search_path`（仅 `main`/`public`）。
  - 只读：`server_version`、`server_version_num`、`server_encoding`、`integer_datetimes`、
    `IntervalStyle`、`is_superuser`、`max_identifier_length`、`session_authorization`。
  - 其余已知参数（`work_mem`、`shared_buffers`、`jit`、`enable_*` 等）`0A000`；
    未知参数 `42704`；只读参数 `55P02`；非法值 `22023`。
- 实现 `SET` / `SET LOCAL` / `RESET` / `RESET ALL` 的作用域：`SET LOCAL` 只在当前事务内
  有效，事务结束（提交/回滚/超时强杀）后恢复；事务回滚会撤销事务内的 `SET`。
- `SHOW` 只回显白名单参数，未知参数报 `42704`。
- 不改变协议层：`ParameterStatus` 仍只在握手时发送（驱动读取启动参数，不依赖 `SET` 回执）。

## Impact

- 受影响 capability：`sql-core`（新增 4 条 requirement）。
- 代码：`dayudb-sql`（settings 模块、Session、parser/AST、txn）、`dayudb-storage` 与
  `dayudb-storage-fjall`（每事务持久性覆盖）。
- 兼容性：`SET` 未知/未实现参数由“成功”变为报错，属于**有意的 BREAKING**，
  目标是让迁移脚本尽早暴露未生效的配置。
