# server-runtime Specification

## Purpose
定义 `dayudb-server` 的运行行为：监听配置、并发连接、共享存储与锁、启动失败与关闭。

## Requirements

### Requirement: 监听与数据目录配置

`dayudb-server` SHALL 支持 `--data <dir>` 与 `--listen <addr>`；`--data` 不存在时 MUST 创建；
端口被占用或目录无法打开 MUST 返回可诊断错误并以非零码退出。

#### Scenario: 默认监听

- **WHEN** 只提供 `--data`
- **THEN** 监听 `127.0.0.1:7890` 并开始接受连接

#### Scenario: 端口占用

- **WHEN** 指定端口已被占用
- **THEN** 启动失败，stderr 说明端口与原因，进程非零退出

### Requirement: 并发连接与共享锁

服务器 SHALL 为每个连接创建独立 Session，并共享同一 Database 与 LockManager；
一个连接未提交的写入 MUST NOT 对其他连接可见；行锁 MUST 跨连接生效。

#### Scenario: 未提交不可见

- **WHEN** 连接 A 在事务中插入但未提交，连接 B 查询
- **THEN** B 看不到该行

#### Scenario: 行锁跨连接

- **WHEN** 连接 A 持有某行 `FOR UPDATE`，连接 B 更新该行
- **THEN** B 等待，直到 A 提交或回滚

### Requirement: 连接隔离与清理

每个连接 MUST 拥有独立事务与 `currval` 会话状态；连接异常断开 MUST 回滚未提交事务并释放锁，
不影响其他连接。

#### Scenario: 会话状态隔离

- **WHEN** 连接 A 调用 `nextval` 后连接 B 调用 `currval`
- **THEN** B 返回 `55000`

#### Scenario: 异常断开清理

- **WHEN** 连接在事务中被强制关闭
- **THEN** 其他连接不再被该事务的锁阻塞

### Requirement: 关闭服务器

收到 SIGINT/SIGTERM SHALL 停止接受新连接；已建立连接 MUST 在完成当前消息后关闭；
关闭过程 MUST NOT 损坏已提交数据。

#### Scenario: 停止接受连接

- **WHEN** 服务器收到 SIGTERM
- **THEN** 不再接受新连接，进程在合理时间内退出

#### Scenario: 已提交数据完整

- **WHEN** 关闭前有已提交事务
- **THEN** 重新启动后数据仍可读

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
