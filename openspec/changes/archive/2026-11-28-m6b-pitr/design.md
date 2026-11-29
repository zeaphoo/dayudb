# Design: m6b-pitr

## Context

- `BufferedTxn`（`crates/dayudb-sql/src/txn.rs`）把所有写缓存在 `writes: BTreeMap<Vec<u8>, Option<Vec<u8>>>`，
  提交时依次写入底层引擎。这是唯一能完整捕获「物理写」的位置。
- 逻辑备份（`dump`）产出 SQL，无法重放物理 key；PITR 需要「物理基线 + 原始写重放」。

## Decisions

### D1. 在提交点记录原始写

`commit_inner` 在把 `writes` 应用到引擎之后、提交之前，追加变更日志条目：
`!chg/{csn:u64 BE}/{seq:u16 BE}` → `revisioned{type=12}` 包住 `key` 与 `Option<value>`。
日志写入与数据写入在同一个底层事务里，因此不可能出现「数据在、日志缺」或反之。

日志自身与 CSN 相关的 key 会被跳过，避免递归。

### D2. CSN 分配与提交串行化

CSN 用进程内 `AtomicU64` 分配，首次使用时扫描日志尾部恢复起点；
`commit_inner` 用一把进程内 `Mutex` 把「分配 CSN → 写日志 → 提交」串起来。
这样即使多个会话并发提交，日志的 CSN 顺序也等于实际提交顺序。
（早先版本把 CSN 计数器写在 Catalog 里，导致每个写事务都写同一个 key，
并发测试直接触发 `40001` 冲突；改为进程内计数后冲突消失。）

### D3. PITR = 物理基线 + 重放

```
dayudb::current_csn(&base)  // 记录基线对应的 CSN
cp -r data base             // 离线拷贝（实例关闭时）
dayudb::changes(&source, base_csn, limit)
dayudb::apply_changes(&target, &entries)   // 逐条 set/delete
```

重放是幂等的原始写，因此不需要理解 schema；代价是基线必须是**物理一致**的目录拷贝。
按 CSN 截断重放即可恢复到任意时间点。

### D4. CLI 只暴露只读入口

`--changes` / `--csn` 用于 CDC 排查；重放由库 API 完成（避免 CLI 误操作直接改库）。
后续物理备份 change 再把 CLI 串起来。

## Risks / Trade-offs

- [日志无清理] → 空间随写入增长；后续加保留策略（记录在 PLAN 的 M6 剩余项）。
- [提交临界区串行化] → 写吞吐的 upper bound 是单写者，与 Fjall `SingleWriter` 一致，未额外恶化。
- [基线必须离线拷贝] → 在线物理备份仍未实现，文档明确写出边界。
