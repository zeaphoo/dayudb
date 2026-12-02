# Tasks

- [x] 1. `Session` 通知状态 + `take_notifications`/`listened_channels`
- [x] 2. 语句入队、提交生效、回滚/aborted/保存点丢弃、同事务去重
- [x] 3. 无事务时立即生效（嵌入式自动提交）
- [x] 4. 协议层 `flush_notifications` 替换字符串扫描拦截
- [x] 5. 测试：`notify.rs`(7) + protocol `notify_is_discarded_on_rollback_and_sent_on_commit`
- [x] 6. 文档：sql-surface/compatibility/operations
