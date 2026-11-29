# Design: m5j-named-types

## Decisions

### D1. `UUID` 是「无载荷」类型，规范化文本存储

`ColumnType::Uuid` 保持 `Copy`；`Value::Uuid(String)` 只存规范化后的 36 字符小写形式
（输入接受无连字符，输出统一带连字符）。编码 tag 13、payload 为文本，索引/排序按文本
（十六进制文本序 == 字节序）。协议二进制格式输出 16 字节。

### D2. ENUM/DOMAIN 用「基类型 + 列上的命名引用」

解析器无法访问 Catalog，因此：
- 列声明里未知的标识符记为 `ColumnDef.type_name`，`ty` 暂用 `Text` 占位；
- 执行阶段 `resolve_column_type` 查 `!cat/en/`、`!cat/dm/`：
  - ENUM → `ty = Text`、`type_ref = "e:name"`；
  - DOMAIN → `ty = base`、`type_ref = "d:name"`，并把域约束折叠到列。

`Column.type_ref` 随表编码（版本 7 → 8，只追加），DML 时据此做枚举校验。

### D3. 域约束折叠

`CREATE TABLE`/`ADD COLUMN` 时：
- `not_null |= domain.not_null`；
- `default = column.default.or(domain.default)`；
- 每条 domain `CHECK (VALUE > 0)` 用「标识符级重写」把 `VALUE` 换成列名，生成表级 CHECK
  `<table>_<column>_domain_check<n>`。

这样 DML 只需要走现有的 CHECK 求值路径，不必新增「域校验」执行分支。
代价是 `ALTER DOMAIN` 不会传播（未实现，文档记录）。

### D4. 枚举校验放在 DML 的关键写路径

`validate_enum_values(tx, table, values)` 在 `insert`、`update`、`update_child_row`
（覆盖 MERGE 与级联）里调用，按 `type_ref = "e:..."` 查标签集。
非空与既有约束仍走原有路径。

### D5. 元数据

- `pg_type`：枚举 `typtype='e'`、域 `typtype='d'`（`typbasetype` 指向基类型）。
- `pg_enum`：每个标签一行，`enumsortorder` 为声明顺序。
- `pg_attribute.atttypid` / `information_schema.columns.udt_name` 使用命名类型的哈希 OID/名字。
- 逻辑备份先导出类型定义，再导出表；列类型按命名类型输出。

## Risks / Trade-offs

- [枚举按文本排序，而非标签声明顺序] → 与 PostgreSQL 不同，文档记录；需要声明顺序排序时可用
  `CASE` 或额外数值列。
- [域约束折叠后不可演进] → 未实现 `ALTER DOMAIN`，重建列才能改约束。
- [`CAST(x AS myenum)` 不支持] → 解析期无法查 Catalog；可通过插入时的隐式校验满足大多数场景。
