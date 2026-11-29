# Design: 静默无操作矩阵

## 1. 入口清单

| 入口 | 原行为 | 现行为 |
| --- | --- | --- |
| `REFRESH MATERIALIZED VIEW CONCURRENTLY` | 丢弃 `concurrently` | `0A000` |
| `DECLARE ... BINARY CURSOR` | 丢弃 `binary` | `0A000` |
| 非默认 `COLLATE`（表达式、列/域定义） | 丢弃排序规则 | `0A000`；`default`/`C`/`POSIX` 接受 |
| `EXPLAIN VERBOSE` / `ANALYZE VERBOSE` | 丢弃 `verbose` | `0A000` |
| `CREATE SEQUENCE ... AS <type>` | 丢弃类型 | `0A000` |
| `PREPARE name (types)` | 丢弃类型列表 | `0A000` |
| 启动包 `options` / `replication` | 忽略 | 握手 `0A000` |
| 启动包 `client_encoding != UTF8` | 忽略 | 握手 `0A000` |
| `DROP FUNCTION f(types)` | 丢弃签名 | 保留（无重载） |

顺带修掉 `parse_revoke` 中误放的 `refresh`/`merge`/`GRANT OPTION` 死代码。

## 2. 静态检查

`scripts/check-silent` 用固定模式匹配解析器中“独立 `eat_word` + 丢弃结果”的写法：

```
self.eat_word("concurrently");
self.eat_word("binary");
self.eat_word("verbose");
let _ = self.parse_type()?;
```

带 `// silent-ok:` 标记的行豁免（目前只有 `DROP FUNCTION` 签名）。
接入 `scripts/ci`，在 clippy 之前运行。

## 3. 矩阵测试

`crates/dayudb/tests/silent_noop.rs` 用 `(sql, sqlstate)` 表逐条断言：
`SET`、schema 限定符、上述选项、目录 schema 只读、以及必须 `42601` 的语法。

## 4. 维护约定

新增语法选项时：

1. 实现或返回 `0A000`/`42601`；
2. 在矩阵测试里加一行；
3. 更新 `docs/compatibility.md` 8.8 的状态列。

## 5. 测试

- `silent_noop.rs`（17 条）
- `scripts/check-silent`（CI）
- 协议层：启动参数拒绝（新增 1 条）
