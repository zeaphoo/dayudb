# Spec Delta

## ADDED Requirements

### Requirement: 认证配置参数

`dayudb-server` SHALL 支持 `--user <name>`（默认 `dayudb`）与 `--password <secret>`；
未提供密码 MUST 使用 trust；提供密码 MUST 启用 SCRAM；密码 MUST NOT 被日志输出。

#### Scenario: 默认 trust

- **WHEN** 只提供 `--data` 与 `--listen`
- **THEN** 客户端无需密码即可连接

#### Scenario: 启用 SCRAM

- **WHEN** 提供 `--user fish --password secret`
- **THEN** 只有用户名 `fish` 与口令 `secret` 的 SCRAM 握手成功

#### Scenario: 密码不出现在日志

- **WHEN** 服务端启动并处理认证
- **THEN** 标准输出/错误中不出现明文密码
