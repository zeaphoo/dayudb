# Tasks

- [x] 1.1 `json.rs`：解析（含 `\uXXXX` 转义）、规范化输出、`get_key`/`get_index`/`contains`/`extract_path`
- [x] 1.2 `ColumnType::Jsonb` + `Value::Jsonb` + 编码 tag 12 + 比较/格式化/`to_jsonb`
- [x] 1.3 `KeyPart::OwnedText`（去掉 `KeyPart` 的 `Copy`）用于 JSONB 索引 key
- [x] 2.1 词法新增 `->`、`->>`、`@>`、`?`（最长匹配）
- [x] 2.2 解析 `->`/`->>`（additive 层）、`@>`/`?`（比较层）
- [x] 2.3 求值：对象键/数组下标（含负下标）、包含判断、键存在判断
- [x] 2.4 函数：`jsonb_typeof`、`jsonb_array_length`、`jsonb_build_object`、`jsonb_extract_path[_text]`、`jsonb_pretty`、`to_jsonb`
- [x] 2.5 元数据：`type_oid=3802`、`udt_name=jsonb`、`format_type` 支持
- [x] 3.1 `tests/m5i.rs`（7 个用例：规范化、数组/路径、包含/存在、构造/转换、索引/排序、元数据、重开库）
- [x] 3.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 3.3 更新 README / docs/compatibility.md
- [x] 3.4 `openspec validate 2026-11-28-m5i-jsonb --strict` 通过
