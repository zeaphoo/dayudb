# PostgreSQL 兼容性

本文件记录 dayudb 当前实际验证过的客户端与工具行为。验证环境为 Linux 上的
PostgreSQL 17 客户端工具与 dayudb `dayudb-server`。

## 客户端矩阵

| 客户端 | 状态 | 已验证能力 |
| --- | --- | --- |
| psql | ✅ | 连接、SELECT/DML/DDL、事务、`\d`、`\dt`、`\di`、`\dv`、`\dn`、`\l`、`\df`、`COPY` |
| psycopg2 | ✅ | 参数化查询、事务、`LISTEN/NOTIFY`、TLS |
| SQLAlchemy | ✅ | 连接、DML、`get_table_names`、`get_columns` |
| PostgreSQL JDBC | ✅ | 连接、Statement、PreparedStatement、`DatabaseMetaData.getTables/getColumns/getPrimaryKeys` |
| pg_regress | ✅ | 适配子集 `tests/pg_regress` 通过 |

## SQL 元数据

已提供只读 `pg_catalog` 视图：

- `pg_class`、`pg_namespace`、`pg_am`
- `pg_attribute`、`pg_attrdef`
- `pg_type`、`pg_index`、`pg_constraint`
- `pg_database`、`pg_proc`、`pg_roles`
- `pg_collation`、`pg_policy`、`pg_enum`
- `pg_description`、`pg_shdescription`
- `pg_sequence`、`pg_statistic_ext`、`pg_publication*`、`pg_inherits`
- `pg_settings`、`pg_tablespace`

已提供只读 `information_schema` 视图：

- `tables`、`columns`、`schemata`
- `views`、`sequences`
- `table_constraints`、`key_column_usage`、`referential_constraints`

高级对象（RLS 策略、发布订阅、继承/分区、外部表）返回空集，但查询不会报错。

## 协议能力

- pgwire v3 Startup、SSLRequest、CancelRequest、Terminate
- trust 与 SCRAM-SHA-256 认证
- Simple Query、Extended Query（Parse/Bind/Describe/Execute/Sync/Close）
- 文本与常用二进制格式码
- `PortalSuspended` 与 `max_rows`
- `CopyInResponse` / `CopyOutResponse` / `CopyData` / `CopyDone`
- 异步 `NotificationResponse`
- TLS（rustls）

## 已知差异

- `COPY` 仅支持文本格式，不支持 `CSV` / `BINARY`。
- 取消请求通过关闭连接实现，不保证正在执行的算子立即中断。
- `LISTEN/NOTIFY` 是单机内存实现，不持久化；服务重启后监听注册清空。
- 没有复制、逻辑复制、两阶段提交。
- `pg_regress` 仅包含适配 dayudb 的小子集，不代表完整 PostgreSQL 回归套件。
- RLS 已支持开关、PERMISSIVE/RESTRICTIVE 策略、`TO role`、`USING`/`WITH CHECK`；
  不支持 `ALTER POLICY`、`leakproof`、安全屏障视图。外键级联等完整性维护路径不施加策略
  （与 PostgreSQL 的 RI 触发器行为一致）。
- 函数/触发器已支持 SQL 与 PL/pgSQL 子集（`BEGIN/END`、`RETURN`、`IF/ELSIF/ELSE`、触发器内 DML）；
  不支持 `DECLARE` 变量、循环、异常、`RAISE`、`SECURITY DEFINER`、`INSTEAD OF`、
  `FOR EACH STATEMENT` 触发器；`DROP FUNCTION` 不检查触发器依赖。
- 物化视图已支持（非并发 `REFRESH`）；生成列已支持（`STORED`）。
- `ANALYZE` 使用固定步长采样并保存 MCV/等深直方图；不支持扩展统计对象、`EXPLAIN (BUFFERS)`。
- `JSONB` 已支持规范化文本、`->`/`->>`/`@>`/`?` 与常用函数；不支持 `#>`/`#>>`（依赖 `text[]`）、
  `jsonb_set`/`jsonb_insert`、`jsonpath`、GIN 路径索引。
- `UUID`、`ENUM`、`DOMAIN` 已支持（域约束在 DDL 时折叠，不支持 `ALTER DOMAIN`/`ALTER TYPE`；
  枚举按文本排序而非标签声明顺序；不支持 `CAST(x AS <enum|domain>)`）。
- 分区表已支持 RANGE/LIST、插入路由与元数据；不支持分区裁剪、`ATTACH/DETACH PARTITION`、
  `DEFAULT` 分区、HASH 分区与分区级索引自动创建。
- 未实现 M5 的 `ARRAY`。
- `RETURNING`、`ON CONFLICT DO NOTHING/DO UPDATE`、`MERGE` 已支持；不支持
  `ON CONFLICT ON CONSTRAINT`、`RETURNING OLD/NEW`、`WHEN MATCHED AND ...`、
  `WHEN NOT MATCHED BY SOURCE`。
- 权限只支持表级 `GRANT/REVOKE`：不支持列级权限、`WITH GRANT OPTION`、`GRANT role TO role`、
  `ON ALL TABLES IN SCHEMA`（均返回 `0A000`）；视图按调用者对基表的权限检查，
  比 PostgreSQL 的「视图属主」语义更严格。
- 外键已支持 `REFERENCES` / `FOREIGN KEY ... ON DELETE|UPDATE`（`NO ACTION`/`RESTRICT`/
  `CASCADE`/`SET NULL`/`SET DEFAULT`）。`NO ACTION` 与 `RESTRICT` 行为等价（无语句级延迟检查），
  不支持 `DEFERRABLE`、`MATCH FULL/PARTIAL`；父表删改通过扫描子表实现，子表外键列没有隐式反向索引。
- `ALTER TABLE` 支持改名、增删列、默认值与 `NOT NULL`、`UNIQUE`/`CHECK` 约束；
  不支持 `ALTER COLUMN ... TYPE`、主键增删、外键。视图 SQL 文本不随表/列改名重写。

## 复现命令

```bash
# psql
psql "host=127.0.0.1 port=7890 user=test dbname=test"

# TLS
openssl req -x509 -newkey rsa:2048 -nodes \
  -keyout key.pem -out cert.pem -days 1 -subj "/CN=localhost"
dayudb-server --data ./data --tls-cert cert.pem --tls-key key.pem
psql "host=127.0.0.1 port=7890 user=test dbname=test sslmode=require"

# pg_regress 子集
./scripts/pg-regress
```
