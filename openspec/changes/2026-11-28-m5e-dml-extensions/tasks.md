# Tasks

## 1. 语法

- [x] 1.1 `RETURNING [* | expr [AS alias], ...]` 解析，挂在 `INSERT`/`UPDATE`/`DELETE`；验证：AST/解析单测
- [x] 1.2 `ON CONFLICT [(cols)] DO NOTHING | DO UPDATE SET ... [WHERE ...]`；验证：解析与错误位置

## 2. 执行

- [x] 2.1 `RETURNING` 列推断与逐行求值（含 `*`、表达式、别名）；验证：三种 DML 各一例
- [x] 2.2 冲突判定：主键、唯一约束、唯一索引；验证：三种冲突来源
- [x] 2.3 `DO NOTHING` 跳过冲突行、`DO UPDATE` 用 `excluded` 覆盖、`WHERE` 过滤；验证：三条路径
- [x] 2.4 `DO UPDATE` 复用 `update_child_row`，CHECK/唯一/外键违规时报错且原行不变；验证：错误路径
- [x] 2.5 事务内 `ON CONFLICT` 回滚；验证：`BEGIN ... ROLLBACK` 后数据不变

## 3. 质量与文档

- [x] 3.1 新增 `crates/dayudb/tests/m5e.rs`（13 个用例）；验证：`cargo test -p dayudb --test m5e`
- [x] 3.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 3.3 更新 `README.md` 能力矩阵
- [x] 3.4 `openspec validate 2026-11-28-m5e-dml-extensions --strict` 通过
