# Proposal: 字符串/正则函数（A5）

## Why

应用查询常用 `split_part`/`initcap`/`translate`/`regexp_replace`/`regexp_matches`；
上游 `strings` 有 45 次 `regexp_matches does not exist`。

## What Changes

- `split_part(text, delim, n)`（n 可为负、0 报错）；
- `initcap`、`translate`；
- `regexp_replace(source, pattern, replacement[, flags])`，支持 `g`/`i`；
- `regexp_matches` 作为 SRF 返回文本数组，支持 `g`/`i`。

## Impact

- 受影响 capability：`sql-core`。
- 未实现 `regexp_split_to_array`、POSIX 字符类差异、反向引用完整语义。
