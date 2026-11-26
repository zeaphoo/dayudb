# Design: m4b-scram

## Context

见 `proposal.md`。M4 握手直接发 AuthenticationOk；M4b 在启动消息之后按配置插入 SASL 流程。
用户只有一个，口令来自服务端启动参数，不引入用户表。

## Decisions

### D1. 认证配置

`AuthConfig { user: String, password: Option<String> }`；`password=None` 为 trust。
`user` 从 StartupMessage 的 `user` 参数读取，必须与配置一致。

### D2. SCRAM 流程

- 服务端发送 AuthenticationSASL（R 码 10），机制列表 `SCRAM-SHA-256`。
- 客户端 SASLInitialResponse 中取 `client-first-message`，解析 `n,,n=...,r=<nonce>`。
- 服务端生成 16 字节 salt 与 18 字节 nonce（base64），`i=4096`，发送 SASLContinue（R 码 11）。
- 客户端 final 含 `c=biws,r=<nonce>,p=<proof>`；服务端用 PBKDF2-HMAC-SHA256 计算
  `ClientKey`、`StoredKey`、`ClientSignature`，校验 `ClientProof`。
- 校验通过发送 SASLFinal（R 码 12，`v=<ServerSignature>`）与 AuthenticationOk。
- 校验失败发送 ErrorResponse `28P01` 并关闭连接。
- 密码比较使用常量时间异或累加，避免计时侧信道。

### D3. 依赖与随机

`sha2`/`hmac`/`pbkdf2`/`base64`/`rand` 均为纯 Rust。salt 与 nonce 每连接随机生成；
不持久化 salt（单用户、每次握手重新生成是允许的，客户端按服务端提供的 salt 计算）。

### D4. 日志与错误

认证失败统一返回 `password authentication failed for user "<user>"`；
不记录密码或 proof。错误信息不区分「用户不存在」与「密码错误」。

## Risks / Trade-offs

- [命令行密码可见于 `ps`] → 文档标注；后续改为配置文件/环境变量。
- [每连接重新生成 salt] → 与标准用户表模型不同，但 SCRAM 校验仍成立。
- [无 TLS] → 口令握手可被嗅探；仅用于可信网络。
- [单用户] → 满足 psql/JDBC 基本认证，用户管理留到后续。

## Migration Plan

默认无 `--password`，行为与 M4 完全一致；提供 `--password` 后启用 SCRAM。
