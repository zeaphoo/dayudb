# Tasks

- [x] 0.1 汇总当前 pg-report 基线与错误类
- [x] 0.2 建立 A/B/C 缺口清单与停止规则
- [x] 0.3 写出 6 步执行计划
- [ ] 1.1 Step 1：A3 Catalog 反查最小集（pg_get_viewdef / pg_index*_has_property / current_setting）
- [ ] 1.2 Step 2：A1 Schema（CREATE/ALTER/DROP SCHEMA + schema 限定对象）
- [ ] 1.3 Step 3：A2 DDL 迁移（ADD/DROP CONSTRAINT、CREATE TABLE LIKE、ADD PRIMARY KEY）
- [ ] 1.4 Step 4：A4 DateStyle、to_timestamp、数字 to_char
- [ ] 1.5 Step 5：A5 regexp/split_part/initcap/translate + A8 EXPLAIN VERBOSE
- [ ] 1.6 Step 6：冻结 B 类，产品门禁切到 tests/compat/
