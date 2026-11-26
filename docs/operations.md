# 运维

## 启动服务端

```bash
dayudb-server --data ./data --listen 127.0.0.1:7890
```

- `--data` 不存在时自动创建；同一目录只允许一个进程打开。
- `--listen` 默认 `127.0.0.1:7890`；端口占用时启动失败。
- 未提供 `--password` 时为 trust 认证；提供后为 SCRAM-SHA-256。
- 仍无 TLS，口令握手可能被嗅探，只用于本地或可信网络。

## 连接

```bash
psql "host=127.0.0.1 port=7890 user=test dbname=test"
```

当前支持：SELECT/INSERT/UPDATE/DELETE/DDL/事务/EXPLAIN；`\dt` 等依赖 `pg_catalog` 的元命令在 M4b 支持。

## 限制

- 线程-连接模型，无连接池与限流。
- 无 TLS/SCRAM。
- 简单查询按分号拆分，不处理字符串字面量中的分号。
- 扩展查询的 Describe 返回 NoData；部分驱动可能要求列元数据。
