# m4-server-features Specification

## Purpose
定义 dayudb 服务端在协议适配层之外需要暴露的 SQL 能力：游标、预处理语句、会话参数、
`COPY`、`LISTEN/NOTIFY`、TLS、查询取消与优雅关闭。这些能力必须与嵌入式形态共享同一套
`Session` 语义，不允许出现服务端专用语义。

## Requirements

### Requirement: SQL 游标

服务器 SHALL 支持 `DECLARE name CURSOR FOR query`、`FETCH`、`MOVE` 与 `CLOSE`；
`FETCH` MUST 按方向与数量返回行，`MOVE` MUST 只移动位置；`COMMIT` 后 MUST 只保留
`WITH HOLD` 游标。

#### Scenario: 分批 FETCH

- **WHEN** 在事务中声明游标并连续执行 `FETCH 2`、`FETCH ALL`
- **THEN** 返回结果按声明顺序分批，游标位置前进

### Requirement: SQL 预处理语句

服务器 SHALL 支持 `PREPARE name AS statement`、`EXECUTE name (params)` 与
`DEALLOCATE name`；`EXECUTE` MUST 使用常量参数执行保存的语句。

#### Scenario: 执行预处理查询

- **WHEN** `PREPARE p AS SELECT $1::BIGINT` 后执行 `EXECUTE p (42)`
- **THEN** 返回 42

### Requirement: 会话参数

服务器 SHALL 支持 `SET name TO value`、`SHOW name` 与 `RESET name`；`SHOW` MUST
返回当前值，未知参数 MUST 返回空字符串或默认值而不是崩溃。

#### Scenario: 设置并读取参数

- **WHEN** `SET application_name TO 'fish'` 后执行 `SHOW application_name`
- **THEN** 返回 `fish`

### Requirement: COPY

服务器 SHALL 支持 `COPY table [(columns)] FROM STDIN` 与 `COPY table TO STDOUT`，
使用文本格式；`\N` MUST 表示 NULL，`FROM STDIN` MUST 逐行插入并返回 `COPY n`。

#### Scenario: COPY FROM STDIN

- **WHEN** psql 发送 `COPY t (id, name) FROM STDIN` 并发送两行数据
- **THEN** 两行插入 `t`，返回 `COPY 2`

#### Scenario: COPY TO STDOUT

- **WHEN** 执行 `COPY t TO STDOUT`
- **THEN** 按制表符分隔发送数据行并以 `COPY n` 完成

### Requirement: LISTEN / NOTIFY

服务器 SHALL 支持 `LISTEN channel`、`UNLISTEN` 与 `NOTIFY channel, payload`；
通知 MUST 以 `NotificationResponse` 异步发送给所有监听连接，断开时 MUST 清理注册。

#### Scenario: 跨连接通知

- **WHEN** 连接 A `LISTEN chan`，连接 B `NOTIFY chan, 'hello'`
- **THEN** A 在空闲时收到 NotificationResponse，payload 为 `hello`

### Requirement: TLS

服务器 SHALL 支持 `--tls-cert` / `--tls-key`；收到 SSLRequest 且有证书时 MUST 回复 `S`
并升级 TLS，随后 Startup、SCRAM 与查询 MUST 在 TLS 上完成。

#### Scenario: psql TLS 连接

- **WHEN** psql 使用 `sslmode=require` 连接启用 TLS 的服务端
- **THEN** 连接、SCRAM 与 SELECT 正常完成

### Requirement: 取消请求

服务器 SHALL 处理成对的 `(pid, secret)` CancelRequest；收到匹配请求 MUST 关闭目标连接。

#### Scenario: 取消长连接

- **WHEN** 新连接发送目标连接的 BackendKeyData
- **THEN** 目标连接被关闭，后续读取返回 EOF

### Requirement: 优雅关闭

收到 SIGINT/SIGTERM 后服务器 MUST 停止 accept、关闭活跃连接并等待连接线程退出，
已提交数据 MUST 保持完整。

#### Scenario: SIGTERM

- **WHEN** 服务端收到 SIGTERM
- **THEN** 进程停止接受连接，活跃连接关闭，进程正常退出

### Requirement: 兼容性回归

仓库 SHALL 提供 `pg_regress` 子集与兼容性说明；`scripts/pg-regress` MUST 在本地
启动 dayudb 并运行 `tests/pg_regress` 下全部用例。

#### Scenario: pg_regress 子集

- **WHEN** 执行 `scripts/pg-regress`
- **THEN** `dayudb_basic` 测试通过
