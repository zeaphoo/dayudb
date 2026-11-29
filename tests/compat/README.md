# 客户端兼容矩阵

`scripts/compat` 启动一个临时 `dayudb-server`，用真实客户端跑一组最小脚本，输出矩阵。
这是 `docs/compatibility.md` 里「已验证」的唯一依据：**没有进矩阵的能力不算已验证**。

## 用法

```bash
./scripts/compat                 # 全量：运行所有已安装/可获取的客户端
./scripts/compat --fast          # 快速子集：只跑 psql（scripts/ci 使用）
./scripts/compat --full --online # 额外下载 JDBC 驱动与 node-postgres 到 target/compat/
./scripts/compat --require psql  # psql 缺失或失败时退出非零
```

- 退出码：任何**实际运行**的客户端失败 → 1；全部 SKIP → 1（除非只是缺少可选客户端，见 `--require`）。
- 依赖下载只发生在 `--online`；默认离线，缺失的客户端记为 SKIP。
- 服务端数据目录是临时目录，脚本退出时清理。`--keep` 保留并打印路径便于排查。

## 客户端与检查内容

| 客户端 | 文件 | 检查 |
| --- | --- | --- |
| psql | `psql.sql` / `psql.expected` | DDL/DML、`RETURNING`、事务回滚、`\d`、**多语句整串原子性** |
| psycopg2 / psycopg3 | `psycopg_client.py` | 参数化、`RETURNING`、回滚、错误后 `ROLLBACK` 恢复 |
| asyncpg | `asyncpg_client.py` | 二进制参数、`transaction()`、`fetchval`、回滚 |
| SQLAlchemy | `sqlalchemy_client.py` | 连接、DML、`get_table_names`、`get_columns`、`get_pk_constraint`、`get_indexes` |
| PostgreSQL JDBC | `JdbcClient.java` | 连接、`Statement`、`PreparedStatement`、事务 |
| node-postgres | `node_client.js` | 连接、参数化查询、行解码、正常关闭 |

## 环境变量

| 变量 | 说明 |
| --- | --- |
| `PYTHON` | 运行 Python 客户端的解释器，默认 `python3` |
| `PORT` | 服务端端口，默认 `7894` |
| `COMPAT_TIMEOUT` | 单个客户端超时秒数，默认 `60` |
| `PGJDBC_JAR` | 覆盖 JDBC 驱动路径（否则用 `target/compat/postgresql.jar`） |

脚本会导出 `PGHOST`/`PGPORT`/`PGUSER`/`PGDATABASE`、`DAYUDB_DSN`、`DAYUDB_URL`、
`DAYUDB_URL_PLAIN` 给各客户端使用。

## 已知不覆盖

- Npgsql / dotnet：尚未接入。
- `pgbench`：初始化脚本依赖未实现的函数，暂不作为门禁。
- SQLAlchemy `get_unique_constraints`：对 `CREATE UNIQUE INDEX` 返回空（与 PG 一致——唯一索引
  不是约束）；`CREATE TABLE ... UNIQUE` 生成的约束可被读取。
