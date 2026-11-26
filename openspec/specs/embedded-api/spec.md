# embedded-api Specification

## Purpose
定义把 dayudb 作为 Rust 库嵌入应用时的使用契约：如何打开数据库、创建会话、执行语句与事务，
以及句柄在线程间的安全边界。服务端形态将来复用同一套会话语义。

## Requirements

### Requirement: 打开与关闭数据库

库 SHALL 提供 `Database::open(path)`，在目录不存在时创建；打开成功 SHALL 返回可复用的 `Database` 句柄；
句柄在所有克隆与连接释放并关闭后 MUST 刷新已提交数据并释放目录锁。

#### Scenario: 首次打开创建目录

- **WHEN** 对一个不存在的路径调用 `Database::open`
- **THEN** 返回成功，目录被创建，后续可建表

#### Scenario: 关闭后可重新打开

- **WHEN** 关闭所有连接并 drop `Database` 后再次 `open` 同一路径
- **THEN** 打开成功，之前提交的数据可读

#### Scenario: 目录不可写

- **WHEN** 路径指向只读目录或无权创建文件的位置
- **THEN** `open` 返回 IO 错误，说明路径与原因，不创建半成品目录

### Requirement: 会话与句柄并发安全

`Database` 与 `Session` MUST 满足 `Send + Sync`；同一进程内 SHALL 允许多个会话并发读写；
会话之间的未提交状态 MUST 相互隔离。

#### Scenario: 多线程并发插入

- **WHEN** 4 个线程各自建立会话，并发插入不同主键
- **THEN** 所有插入成功，最终行数等于插入总数，无重复或丢失

#### Scenario: 未提交状态隔离

- **WHEN** 会话 A 开启事务并插入一行但未提交，会话 B 同时查询该表
- **THEN** 会话 B 看不到该行

### Requirement: 语句执行与结果集

会话 SHALL 提供执行 DDL/DML 的 `execute` 与返回结果集的 `query`；
`query` 返回的列元数据 MUST 包含列名与类型，行值 MUST 可按类型安全读取；
结果集 SHALL 可按行迭代访问；M0 允许在返回前物化，后续里程碑引入流式执行。

#### Scenario: 读取列元数据

- **WHEN** 执行 `SELECT id, name FROM users`
- **THEN** 结果暴露两列，名称分别为 `id` 与 `name`，类型与表定义一致

#### Scenario: 类型安全取值

- **WHEN** 对 `BIGINT` 列按字符串类型取值
- **THEN** 返回类型错误，而不是静默转换或 panic

### Requirement: 参数绑定

`execute` 与 `query` SHALL 支持 `$1`、`$2` … 位置参数；参数 MUST 以类型化值传入；
参数数量或类型不匹配 MUST 返回明确错误，且 MUST NOT 通过字符串拼接构造 SQL。

#### Scenario: 按主键查询

- **WHEN** 执行 `SELECT * FROM users WHERE id = $1` 并传入 `1i64`
- **THEN** 返回主键为 1 的行

#### Scenario: 参数数量错误

- **WHEN** SQL 含 `$1` 与 `$2`，但只传入一个参数
- **THEN** 返回参数数量不匹配错误，语句不执行

### Requirement: 事务对象

会话 SHALL 提供 `transaction()` 返回显式事务对象；事务对象 MUST 提供 `commit` 与 `rollback`；
未提交即被 drop 的事务 MUST 自动回滚；提交失败 MUST 返回错误并保证数据不处于部分提交状态。

#### Scenario: drop 自动回滚

- **WHEN** 事务插入一行后未调用 `commit` 即被 drop
- **THEN** 该行不可见

#### Scenario: 提交失败

- **WHEN** 提交时底层返回冲突或 IO 错误
- **THEN** `commit` 返回错误，事务内写入不生效，会话仍可继续使用

### Requirement: 错误类型

库 SHALL 返回结构化错误，至少包含 SQLSTATE 与人类可读信息；
调用方 MUST 能区分语法错误、约束错误、IO 错误与不支持的语法，而不需要解析字符串。

#### Scenario: 按类别匹配错误

- **WHEN** 执行违反唯一约束的插入
- **THEN** 调用方可通过错误枚举或 SQLSTATE 判断为唯一约束错误，而不依赖错误文本

### Requirement: 扩展类型值

嵌入式 API 的 `Value` SHALL 覆盖 M1 新增类型（decimal、日期、时间、时间戳、带时区时间戳、间隔、字节串），
并提供类型化构造与取值；参数绑定 MUST 保留类型，不得退化为字符串。

#### Scenario: 绑定 NUMERIC 参数

- **WHEN** 以 `NUMERIC` 值绑定 `$1` 查询
- **THEN** 比较按 decimal 数值进行，`1.10` 与 `1.1` 视为相等

#### Scenario: 绑定时间戳参数

- **WHEN** 以带微秒的 `TIMESTAMP` 绑定参数并查询
- **THEN** 返回精确匹配的行，不丢微秒

#### Scenario: 类型化取值错误

- **WHEN** 对 `DATE` 列按 `BYTEA` 类型取值
- **THEN** 返回类型错误，不进行隐式转换

### Requirement: 事务隔离与锁错误

嵌入式调用方 MUST 能在不解析错误文本的情况下区分隔离级别冲突（`40001`）、死锁（`40P01`）、
锁等待超时（`55P03`）与保存点错误（`3B001`）。

#### Scenario: 按 SQLSTATE 重试

- **WHEN** 并发事务提交产生写写冲突
- **THEN** 调用方拿到 `40001` 并可在新事务中重试

#### Scenario: 死锁可识别

- **WHEN** 两个事务互相等待对方持有的行锁
- **THEN** 其中一个返回 `40P01`，另一个继续执行
