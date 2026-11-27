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

当前支持：SELECT/INSERT/UPDATE/DELETE/DDL/事务/EXPLAIN；扩展查询支持 Describe 列元数据、
文本/二进制格式码与 portal 分批。psql 的 `\d`、`\dt`、`\di`、`\dv`、`\dn`、`\l`、`\df`
以及 `information_schema` 元数据查询可用；RLS、发布订阅、继承/分区等高级 Catalog
条目返回空集。

## 限制

- 线程-连接模型，无连接池与限流。
- 无 TLS；SCRAM-SHA-256 已支持，但口令握手在无 TLS 时可能被嗅探。
- `COPY`、`LISTEN/NOTIFY`、SQL 游标与取消键尚未实现。
- 简单查询按词法切分（引号、注释、美元引号），但仍不支持 `COPY` 等流式语句。
- 扩展查询的二进制格式覆盖常用类型；NUMERIC 的 NaN/Infinity 暂不支持。
