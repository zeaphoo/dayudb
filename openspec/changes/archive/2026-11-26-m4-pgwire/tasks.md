# Tasks

## 1. crate 与协议编解码

- [x] 1.1 新建 `dayudb-server` crate 与二进制，加入 workspace 与 `scripts/check-deps`；验证：`cargo check`、依赖方向通过
- [x] 1.2 实现 pgwire 消息读写：长度上限、类型字节、大端整数、Startup/SSLRequest 识别；验证：单元测试覆盖截图与超长消息
- [x] 1.3 实现错误/参数/行描述消息编码；验证：字节级快照测试

## 2. 启动与认证

- [x] 2.1 SSLRequest 回复 `N` 并继续 Startup；v3 协议接受、其他版本报错；验证：socket 集成测试
- [x] 2.2 发送 AuthenticationOk、ParameterStatus（version/encoding/date style）、BackendKeyData、ReadyForQuery；验证：psql 可连接
- [x] 2.3 Terminate 关闭连接并回滚事务；验证：断开后无锁残留

## 3. 简单查询

- [x] 3.1 `Query` 执行单条/多条 SQL；验证：`SELECT 1`、`CREATE + INSERT`、事务语句
- [x] 3.2 RowDescription/DataRow/CommandComplete 编码（SELECT/DML/DDL 标签）；验证：字节与 psql 输出
- [x] 3.3 ErrorResponse（SQLSTATE/message/position）+ ReadyForQuery，错误后可继续；验证：错误后再次查询
- [x] 3.4 ReadyForQuery 事务状态 I/T/E；验证：BEGIN/失败/ROLLBACK 序列

## 4. 扩展查询

- [x] 4.1 Parse/Bind/Describe/Execute/Sync 最小闭环，文本参数解析；验证：`SELECT $1` 绑定 42
- [x] 4.2 命名 statement/portal 与 Close；验证：关闭后使用报错
- [x] 4.3 扩展查询错误后 Sync 恢复；验证：错误 + Sync + 新查询

## 5. 运行时

- [x] 5.1 CLI：`--data`、`--listen`、默认地址；验证：`--help` 与端口占用错误
- [x] 5.2 线程-连接模型，共享 Database/LockManager；验证：两连接并发插入与未提交隔离
- [x] 5.3 SIGINT/SIGTERM 停止 accept；验证：关闭后重启数据完整
- [x] 5.4 多连接并发压力：4 连接 × 50 次插入/查询；验证：无死锁、数据计数正确

## 6. 文档与验收

- [x] 6.1 更新 `README.md`、`docs/architecture.md`、`docs/operations.md`（连接示例与限制）；验证：文档可照做
- [x] 6.2 psql 手动验收：连接、SELECT、INSERT、事务、错误；验证：记录命令与输出
- [x] 6.3 `openspec validate m4-pgwire --strict`；验证：零错误零警告
