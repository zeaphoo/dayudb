# Tasks

## 1. 扩展查询消息完整性

- [x] 1.1 Parse / Bind / Close 分别返回 `ParseComplete` / `BindComplete` / `CloseComplete`；验证：协议集成测试
- [x] 1.2 重复命名 statement/portal 返回 `42P05` / `42P03`；验证：错误路径测试
- [x] 1.3 扩展查询出错后忽略后续消息直到 Sync；验证：错误后 Parse 被丢弃、Sync 后可继续

## 2. Describe 与参数元数据

- [x] 2.1 statement Describe 返回 `ParameterDescription` + `RowDescription` / `NoData`；验证：`SELECT $1`
- [x] 2.2 portal Describe 返回 `RowDescription` / `NoData` 并标记已描述；验证：Execute 不重复发 RowDescription
- [x] 2.3 Parse 未给参数类型时按 SQL 中最大 `$n` 生成 TEXT OID；验证：`SELECT $1` 参数描述计数为 1

## 3. 格式码与 portal 分批

- [x] 3.1 Bind 解析参数/结果格式码并支持逐参数列表；验证：二进制 INT4 参数与 BIGINT 结果
- [x] 3.2 实现常用类型的二进制参数解码与结果编码；验证：数值 binary round-trip 单测
- [x] 3.3 Execute 解析 `max_rows`，返回 `PortalSuspended` 并可继续执行；验证：3 行结果分两次读取

## 4. 简单查询与启动参数

- [x] 4.1 `split_sql` 跳过单/双引号、行/块注释、美元引号中的分号；验证：`SELECT 'a;b'`
- [x] 4.2 空查询/仅注释查询返回 `EmptyQueryResponse`；验证：`; -- comment`
- [x] 4.3 启动阶段补充 `server_version_num`、`standard_conforming_strings`、`TimeZone` 等 ParameterStatus；验证：启动消息断言

## 5. 质量与文档

- [x] 5.1 `cargo test -p dayudb-server` 通过；验证：10 个协议集成测试 + 6 个单测
- [x] 5.2 `cargo clippy -p dayudb-server --all-targets -- -D warnings` 通过
- [x] 5.3 更新 `README.md` / `docs/operations.md` 中关于 Describe、格式码与限制的说明
- [x] 5.4 `openspec validate 2026-11-27-m4c-pgwire-compat --strict` 通过
- [x] 5.5 真实客户端冒烟：psql 简单查询、psycopg2 参数化 INSERT/SELECT 通过
