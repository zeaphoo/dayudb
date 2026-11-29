# Tasks

## 1. 元数据传播

- [x] 1.1 `DeclaredColumn` 与 `ColumnInfo.declared`；`ColumnMeta.declared`
- [x] 1.2 `table_column_meta`/物化视图/`relation_columns` 填充；投影与 `describe` 透传
- [x] 1.3 公开 `declared_oid`/`declared_size`（与 `format_type` 同源）

## 2. 协议

- [x] 2.1 `RowDescription` 使用声明 OID/typlen/typmod，表达式回退规范类型
- [x] 2.2 `encode_binary` 按 OID 编码 int2/int4/oid 家族/float4/字符串
- [x] 2.3 `parse_binary_parameter` 接受 oid 家族

## 3. 测试与文档

- [x] 3.1 协议测试：OID/typmod/typlen、Describe 与 Execute 一致
- [x] 3.2 协议测试：二进制 int4/float4 宽度
- [x] 3.3 `crates/dayudb/tests/describe.rs` 断言声明类型
- [x] 3.4 文档：`docs/type-mapping.md`、`docs/compatibility.md` 去掉“仍报规范类型”
- [x] 3.5 勾选路线图 1.4；`scripts/ci` 全绿；归档本 change
