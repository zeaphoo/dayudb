# Tasks

## 1. Catalog 外键元数据

- [x] 1.1 `ForeignKey` / `ReferentialAction` 类型与 `Table::foreign_keys` 字段；验证：`cargo check` 全 crate 编译通过
- [x] 1.2 `encode_table` 版本 4 追加外键段，`decode_table` 兼容版本 3；验证：round-trip 单测 + 用版本 3 字节样本解码得到空外键
- [x] 1.3 `Table::foreign_key_target`（引用列为主键时返回主键列）等只读辅助；验证：单测覆盖「省略引用列」与「显式引用列」两种情况

## 2. 语法

- [x] 2.1 列级 `REFERENCES t [(col)]` 与表级 `FOREIGN KEY (cols) REFERENCES ...` 解析，含 `ON DELETE` / `ON UPDATE` 动作；验证：AST 断言与错误位置
- [x] 2.2 `ALTER TABLE ... ADD CONSTRAINT name FOREIGN KEY (...) REFERENCES ...`；验证：解析成功、`DROP CONSTRAINT` 可删除
- [x] 2.3 `DROP TABLE ... [CASCADE|RESTRICT]`；验证：AST 带 `cascade` 标志，默认 `false`

## 3. DML 完整性检查

- [x] 3.1 子表 `INSERT` / `UPDATE`：任一分量为 NULL 跳过；否则父行必须存在，缺失返回 `23503`；验证：单列、复合、自引用三种外键
- [x] 3.2 父表 `DELETE`：`NO ACTION`/`RESTRICT` 有子行返回 `23503`，`CASCADE` 删子行，`SET NULL` 置空，`SET DEFAULT` 置默认值；验证：四种动作各一例
- [x] 3.3 父表 `UPDATE` 被引用列：按同样四种动作传播；验证：`CASCADE` 更新子行值
- [x] 3.4 级联链（父→子→孙）在同一事务内完成，深度超限返回 `0A000`；验证：三层级联删除与深层自引用

## 4. DDL 依赖规则

- [x] 4.1 建外键时校验：列存在、数量一致、类型一致（`42804`）、父列唯一（`42830`）、`SET NULL` 要求可空；验证：五种错误路径
- [x] 4.2 `DROP TABLE` 被引用 → `2BP01`，`CASCADE` 删除引用方外键；验证：删表后子表仍可插入
- [x] 4.3 `TRUNCATE` 被引用表 → `0A000`；`DROP COLUMN` 被外键使用 → `2BP01`，`CASCADE` 跨表删除外键；验证：两条错误路径
- [x] 4.4 `RENAME TABLE` / `RENAME COLUMN` 同步更新外键引用（含自引用）；验证：改名后父子关系仍生效

## 5. 元数据投影

- [x] 5.1 `pg_constraint` 输出 `contype='f'`，含 `confrelid`、`confkey`、`confupdtype`、`confdeltype`；验证：查询外键约束行
- [x] 5.2 `information_schema.table_constraints` / `key_column_usage` / `referential_constraints` 返回真实外键；验证：三条查询各一例
- [x] 5.3 psql `\d child` 显示 `FOREIGN KEY ... REFERENCES`；验证：手工 psql 验收

## 6. 质量与文档

- [x] 6.1 新增 `crates/dayudb/tests/m5b.rs`；验证：`cargo test -p dayudb --test m5b`
- [x] 6.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 6.3 更新 `README.md` 与 `docs/compatibility.md`：外键能力、`NO ACTION`=`RESTRICT`、无反向索引的性能说明
- [x] 6.4 `openspec validate 2026-11-28-m5b-referential-integrity --strict` 通过