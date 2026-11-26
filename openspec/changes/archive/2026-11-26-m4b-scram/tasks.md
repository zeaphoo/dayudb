# Tasks

## 1. 配置与依赖

- [x] 1.1 增加 `sha2`/`hmac`/`pbkdf2`/`base64`/`rand` 依赖；验证：`cargo tree` 无 C 依赖
- [x] 1.2 `AuthConfig` 与 CLI `--user` / `--password`；验证：`--help` 与默认 trust 连接

## 2. SCRAM 协议

- [x] 2.1 发送 AuthenticationSASL 与机制列表；验证：psql 触发口令提示
- [x] 2.2 解析 client-first/server-first/client-final 并计算 proof；验证：RFC 示例向量单测
- [x] 2.3 校验通过发送 SASLFinal + AuthenticationOk；验证：psql 正确口令连接
- [x] 2.4 失败返回 `28P01` 并统一文案；验证：错误口令/错误用户

## 3. 安全与测试

- [x] 3.1 常量时间 proof 比较；验证：代码审查 + 单测
- [x] 3.2 日志不含密码/salt/proof；验证：抓取 stderr
- [x] 3.3 psql 手动验收：trust、SCRAM 正确、SCRAM 错误；验证：记录命令
- [x] 3.4 `openspec validate m4b-scram --strict`；验证：零错误零警告
