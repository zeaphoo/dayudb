# Tasks

- [x] 1. `copy.rs`：`CopyOptions`/`CopyFormat` + 文本/CSV 编解码 + 单元测试
- [x] 2. ast/parser：`Statement::Copy(CopyStatement)`；`WITH (...)` 与旧式选项；不支持项 `0A000`
- [x] 3. exec：文件形式 `COPY` 走统一选项（INSERT 路径复用约束/索引/触发器）
- [x] 4. server：`parse_copy` 取代字符串扫描；STDIN 文本逐行、CSV 缓冲解析；STDOUT 按格式输出
- [x] 5. 测试：`copy_format`（文件）、`scripts/compat` psql 增加 STDIN/STDOUT CSV
- [x] 6. 文档：sql-surface/compatibility
