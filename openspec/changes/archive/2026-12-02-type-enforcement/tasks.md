# Tasks

## 1. AST 与解析

- [x] 1.1 `ast::CastType { ty, declared, modifier }`，`Expr::Cast` 携带 typmod
- [x] 1.2 parser 两处 cast 改用 `parse_type_spec()` 并构造 `CastType`

## 2. 执行期约束

- [x] 2.1 `exec::enforce_declared`：varchar/bpchar/int2/int4/float4/numeric
- [x] 2.2 `exec::coerce_column` 并替换 9 处写入调用
- [x] 2.3 `exec::cast_typed`：显式转换的截断与范围检查；更新 `Expr::Cast` 的 7 处匹配

## 3. 测试与文档

- [x] 3.1 `crates/dayudb/tests/type_enforcement.rs`（写入边界、CAST、CHAR 尾随空格）
- [x] 3.2 更新既有测试中依赖“不校验”的断言
- [x] 3.3 文档：`docs/type-mapping.md`（改写“声明类型不改变语义”）、
      `docs/compatibility.md`（BREAKING 与 CHAR 偏离）、`docs/sql-surface.md`
- [x] 3.4 勾选路线图 1.3；`scripts/ci` 全绿；归档本 change
