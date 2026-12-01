# Design

## 分类原则

- A：真实客户端/ORM/psql 会调用的 SQL、Catalog、DDL、协议能力。
- B：PG 回归专用对象（几何、继承、全文、规则、发布订阅、内部类型、C 函数）。
- C：harness 环境差异（DateStyle/PGTZ、pg_regress 变量、函数重载）。

## 执行顺序

1. A3 Catalog 反查最小集（低风险，直接改善 psql/ORM 反射）。
2. A1 Schema（结构性，解锁多 schema 迁移）。
3. A2 DDL 迁移（约束/LIKE/主键新增）。
4. A4 日期时间与格式化。
5. A5 字符串/正则 + A8 诊断。
6. 收敛：冻结 B、门禁切到客户端脚本。

## 验收

每个 A 项一个独立 OpenSpec change，带测试与文档；B/C 不再开 change。
