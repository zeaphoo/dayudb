# Design: 9 个 ◐ 项

## 1. 枚举 MIN/MAX
`compute_aggregates` 在 min/max 且参数是枚举列时，按 `enum_rank` 选标签（返回原标签）。

## 2. DEFAULT 关键字
现状已正确（`INSERT`/`UPDATE` 赋值位置、`DEFAULT VALUES`）；补一条矩阵测试后标 ✅。

## 3. 非数组下标
`Expr::Index` 的宽松分支收窄到「列声明类型是 `int2vector`/`oidvector`/`regproc`/`int2vector` 家族」
（目录 view 依赖）；其余 `42804 cannot subscript type X`。

## 4. VACUUM
- `VACUUM [table]`：空操作（Fjall 无回收），命令标签 `VACUUM`；
- `VACUUM ANALYZE [table]`：执行 `ANALYZE`（真更新统计）；
- `VACUUM FULL` / `FREEZE` / 其他选项：`0A000`。

## 5. 表空间 / CLUSTER ON / 存储参数（元数据）
- `CREATE TABLESPACE <n> [LOCATION ...]` 写 catalog 对象（名字唯一），`DROP TABLESPACE` 删除；
  `pg_tablespace` 投影真实行；
- `CREATE TABLE ... TABLESPACE x` / `ALTER TABLE ... SET TABLESPACE x` 记录表上的
  `tablespace` 字段并投影到 `pg_class.reltablespace`；数据仍在唯一 keyspace（文档标注）；
- `ALTER TABLE ... SET/RESET (fillfactor=..., autovacuum_...)` 保存到 `reloptions` 并投影；
- `ALTER TABLE ... CLUSTER ON <index>` 记录 `indisclustered`（PG 的该语句只做标记，语义一致）。

## 6. ALTER DOMAIN
更新 `DomainType`：`SET/DROP NOT NULL`、`SET/DROP DEFAULT`、`ADD CONSTRAINT ... CHECK`
（校验已有引用表）、`DROP CONSTRAINT`、`RENAME TO`、`VALIDATE CONSTRAINT`（对 `NOT VALID`
的域约束）。引用列的定义在解析期展开，所以修改只影响**之后**的定义；已有列保持原约束
（PG 会重建依赖列，这里文档标注差异）。

## 7. 8 种表锁模式
`LockManager` 增加 `mode: LockMode`（8 种）；表锁键使用 mode 集合，冲突矩阵按 PG 表格；
行锁仍是共享/排他。`LOCK TABLE ... IN <mode> MODE` 全部按真实模式加锁。

## 8. HASH / DEFAULT 分区
- `PARTITION BY HASH (col)` + `FOR VALUES WITH (MODULUS m, REMAINDER r)`：路由按
  FNV-1a(编码值) % m == r（内部实现相关，与 PG 的哈希函数不同，文档标注）；
- `DEFAULT` 分区：路由兜底；`ATTACH` 校验行必须只属于该分区；
- 裁剪：HASH 不支持（保守全扫）；`DEFAULT` 分区始终保留。

## 9. 多用户认证
- 角色新增 `password`（SCRAM 校验子：iterations/salt/stored_key/server_key）与 `login`；
- 启动握手：`user` 参数查 catalog；角色 `LOGIN` 且配置了密码 → SCRAM-SHA-256；
  未配置密码 → 按服务端 `--auth` 决定 trust/拒绝（`28000`）；
- `pg_authid`/`pg_shadow`（只对超级用户显示密码列）/`pg_roles` 投影；
- `SET ROLE`、schema 级 `GRANT/REVOKE ... ON SCHEMA` 持久化，`CREATE TYPE/DOMAIN/SCHEMA`
  改为要求 schema `CREATE` 权限（超级用户仍可）。
