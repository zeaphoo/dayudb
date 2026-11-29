# Tasks

## 1. SQL 层

- [x] 1.1 `Error::Sql` 增加 `detail`/`hint` 与构造器/访问器
- [x] 1.2 唯一/主键/外键/非空错误补 `DETAIL`，类型不匹配补 `HINT`

## 2. 服务端

- [x] 2.1 `ErrorInfo` 与 `write_error` 发送 `D`/`H`，`P` 转 1-based 字符位置
- [x] 2.2 所有 `write_error` 调用点传入语句文本（含扩展协议 `fail_sql`）

## 3. 测试与文档

- [x] 3.1 协议测试：`D`/`H`/`P` 字段与多字节位置
- [x] 3.2 文档：`docs/compatibility.md` 错误字段表
- [x] 3.3 勾选路线图 1.5；`scripts/ci` 全绿；归档本 change
