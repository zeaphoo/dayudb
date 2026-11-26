# Proposal: m4b-scram

## Why

M4 只有 trust 认证，任何能连到端口的人都能读写数据库，不能用于共享环境。
M4b 增加 SCRAM-SHA-256 口令认证，让 psql/JDBC 可以用标准密码握手连接。

## What Changes

- `dayudb-server` 新增 `--user`（默认 `dayudb`）与 `--password`；
  未提供 `--password` 时保持 trust 认证（向后兼容）。
- 启动握手支持 SCRAM-SHA-256（RFC 5802/7677）：AuthenticationSASL、
  SASLInitialResponse、SASLContinue、SASLFinal、AuthenticationOk。
- 用户名或口令错误返回 SQLSTATE `28P01`，不泄露具体原因。
- 密码不写入日志，不以明文出现在进程参数之外的位置（M4b 仍从命令行读取，后续改为配置文件）。

**明确不做**：TLS、用户表/多用户、`pg_catalog` 兼容、`COPY`、取消键、连接池。

## Capabilities

### New Capabilities

- `authentication`：SCRAM-SHA-256 握手、口令校验、认证失败错误与 trust 回退。

### Modified Capabilities

- `server-runtime`：新增 `--user` / `--password` 配置与密码处理约束。

## Impact

- 新增依赖（纯 Rust）：`sha2`、`hmac`、`pbkdf2`、`base64`、`rand`。
- 握手逻辑增加 SASL 分支；trust 模式行为不变。
- 密码以命令行参数传入，文档标注风险；配置文件与密钥管理留到后续。
