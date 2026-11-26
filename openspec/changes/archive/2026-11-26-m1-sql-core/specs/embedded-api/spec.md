# Spec Delta

## ADDED Requirements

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
