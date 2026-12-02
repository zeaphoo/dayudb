# Proposal: 收敛 `sql-surface.md` 剩余的 9 个 ◐ 项

## Why

`s docs/sql-surface.md` 只剩 9 个部分支持项。它们要么是静默近似（枚举 `MIN/MAX`、
表空间/存储参数空操作、非数组下标宽松），要么是缺功能（多用户登录、`HASH`/`DEFAULT` 分区、
8 种表锁模式、`ALTER DOMAIN`、`VACUUM ANALYZE`）。逐个实现或改成显式报错。

## What Changes（按依赖顺序）

| # | 项 | 目标 |
| --- | --- | --- |
| 1 | 枚举 `MIN/MAX` | 按定义顺序；返回标签 |
| 2 | `DEFAULT` 关键字 | 覆盖检查后标 ✅（语义本就正确） |
| 3 | 非数组下标 | 只有目录 view 的 `int2vector`/`oidvector` 列保留宽松，其余 `42804` |
| 4 | `VACUUM` | `VACUUM [ANALYZE]` 真跑 ANALYZE；`VACUUM FULL` → `0A000` |
| 5 | 表空间 / `CLUSTER ON` / 存储参数 | 作为**持久化元数据**实现（`reltablespace`/`indisclustered`/`reloptions`），不做物理分离 |
| 6 | `ALTER DOMAIN` | `SET/DROP NOT NULL`、`SET/DROP DEFAULT`、`ADD/DROP CONSTRAINT`、`RENAME TO`、`VALIDATE` |
| 7 | 8 种表锁模式 | `LockManager` 支持 PG 冲突矩阵（表锁） |
| 8 | `HASH`/`DEFAULT` 分区 | 路由 + 边界校验 + 裁剪（HASH 按 `MODULUS/REMAINDER`） |
| 9 | 多用户认证 | 角色密码（SCRAM 校验子落盘）、`pg_authid`、`SET ROLE`、schema 级 `GRANT`、`CREATE TYPE` 权限 |

## Impact

`dayudb-catalog`（元数据字段）、`dayudb-sql`（parser/exec/lock/session）、`dayudb-server`
（启动认证）、文档与测试。存储格式：新增 catalog 字段按「缺省即旧行为」解码，向后兼容。
