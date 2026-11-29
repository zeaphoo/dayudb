# Tasks

## 1. 词法与存储

- [x] 1.1 词法支持美元引号 `$$...$$` / `$tag$...$tag$`；验证：函数体可正确取出
- [x] 1.2 `!cat/fn/` 与 `!cat/tg/{table}/` 元数据与编码；验证：函数/触发器重开库后仍可用

## 2. 函数

- [x] 2.1 `CREATE [OR REPLACE] FUNCTION ... RETURNS ... LANGUAGE sql|plpgsql AS ...`、`DROP FUNCTION`；验证：建/改/删/权限
- [x] 2.2 SQL 语言函数：`$n` 与参数名、可在 `SELECT`/`WHERE` 调用、返回多行返回 `21000`；验证：三种调用位置
- [x] 2.3 PL/pgSQL 子集：`BEGIN/END`、`RETURN`、`IF/ELSIF/ELSE`、`NULL`；验证：符号函数三值
- [x] 2.4 语法错误在创建时报出（SQL 体必须是 SELECT；未知语句 `0A000`）

## 3. 触发器

- [x] 3.1 `CREATE/DROP TRIGGER`（BEFORE/AFTER、INSERT/UPDATE/DELETE 组合、`FOR EACH ROW`、`WHEN`）；验证：管理规则与错误码
- [x] 3.2 BEFORE 触发器可 `RETURN NULL` 取消行、`RETURN NEW` 放行；验证：批量插入只保留合法行
- [x] 3.3 AFTER 触发器可执行 DML（`NEW.col` 注入）；验证：审计表写入
- [x] 3.4 递归深度上限；验证：自触发函数返回 `54001`
- [x] 3.5 `DROP TABLE` 清理触发器；验证：重建同名表无触发器

## 4. 质量与文档

- [x] 4.1 新增 `crates/dayudb/tests/m5g.rs`（9 个用例）；验证：`cargo test -p dayudb --test m5g`
- [x] 4.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 4.3 更新 `README.md` 与 `docs/compatibility.md`：函数/触发器支持范围与未实现项
- [x] 4.4 `openspec validate 2026-11-28-m5g-functions-triggers --strict` 通过
