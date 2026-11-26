# authentication Specification

## Purpose
定义 dayudb 服务端使用 SCRAM-SHA-256 进行口令认证的握手行为、口令校验规则、失败错误码，以及未配置密码时的 trust 回退语义，确保标准 PostgreSQL 客户端可以使用密码安全连接。

## Requirements

### Requirement: SCRAM 机制通告

启用密码认证时，服务器 SHALL 在 Startup 后发送 AuthenticationSASL 并通告 `SCRAM-SHA-256`；
未启用密码时 MUST 直接发送 AuthenticationOk（trust）。

#### Scenario: 启用口令

- **WHEN** 服务端以 `--password` 启动，客户端发起 Startup
- **THEN** 服务器发送 AuthenticationSASL，机制列表包含 `SCRAM-SHA-256`

#### Scenario: 未启用口令

- **WHEN** 服务端未配置密码
- **THEN** 服务器直接发送 AuthenticationOk，不进入 SASL 流程

### Requirement: SCRAM 握手与校验

服务器 SHALL 完成 SCRAM-SHA-256 的 client-first / server-first / client-final / server-final 流程；
口令正确时 MUST 发送 AuthenticationOk；校验 MUST 使用 PBKDF2-HMAC-SHA256 与常量时间比较。

#### Scenario: 正确口令

- **WHEN** 客户端使用正确用户名与口令完成 SCRAM
- **THEN** 握手成功并进入 ReadyForQuery

#### Scenario: 错误口令

- **WHEN** 客户端提供错误口令
- **THEN** 服务器返回 SQLSTATE `28P01` 并关闭连接

#### Scenario: 错误用户名

- **WHEN** Startup 的 user 与配置不一致
- **THEN** 返回 `28P01`，不区分用户不存在与口令错误

### Requirement: 认证信息保护

服务器 MUST NOT 在日志或错误信息中包含口令、salt 或 proof；
认证失败信息 MUST 使用统一文案，避免泄露账户是否存在。

#### Scenario: 失败文案统一

- **WHEN** 用户不存在或口令错误
- **THEN** 两种情况的错误文本一致
