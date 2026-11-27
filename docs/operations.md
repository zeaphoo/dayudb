# 运维

## 启动服务端

```bash
dayudb-server --data ./data --listen 127.0.0.1:7890
```

- `--data` 不存在时自动创建；同一目录只允许一个进程打开。
- `--listen` 默认 `127.0.0.1:7890`；端口占用时启动失败。
- 未提供 `--password` 时为 trust 认证；提供后为 SCRAM-SHA-256。
- 提供 `--tls-cert` / `--tls-key` 时启用 TLS；建议公网/共享环境始终启用。
- 服务端在 SIGINT/SIGTERM 后停止 accept、关闭活跃连接并等待线程退出。

## 连接

```bash
psql "host=127.0.0.1 port=7890 user=test dbname=test"
```

当前支持：SELECT/INSERT/UPDATE/DELETE/DDL/事务/EXPLAIN；扩展查询支持 Describe 列元数据、
文本/二进制格式码与 portal 分批。psql 的 `\d`、`\dt`、`\di`、`\dv`、`\dn`、`\l`、`\df`
以及 `information_schema` 元数据查询可用；RLS、发布订阅、继承/分区等高级 Catalog
条目返回空集。

## 限制

- 线程-连接模型，无连接池与限流。
- 未启用 TLS 时口令握手可能被嗅探。
- `COPY` 仅支持文本格式（不支持 CSV/BINARY）；`\N` 表示 NULL。
- 取消请求通过关闭目标连接实现；长查询不会立即收到算子级取消。
- `LISTEN/NOTIFY` 为单机内存实现，重启后监听注册清空。
- 扩展查询的二进制格式覆盖常用类型；NUMERIC 的 NaN/Infinity 暂不支持。
