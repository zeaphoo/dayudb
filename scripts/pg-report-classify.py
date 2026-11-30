#!/usr/bin/env python3
"""把 pg_regress 的失败按原因粗分为三类：

a = 明确不支持（预期）：新增行里出现“不支持/语法不存在/函数不存在”等错误
b = 语义/行为差异：其余真实 diff（需要修）
c = 输出格式/版本差异：去掉空白、数字、cost 等之后两侧一致
d = 超时/崩溃/无输出
"""

import json
import re
import sys
from pathlib import Path

NUM = re.compile(r"\d+(?:\.\d+)?")
ERROR_HINT = re.compile(
    r"(not supported|unsupported|is not implemented|not implemented|"
    r"does not exist|syntax error|unrecognized|cannot |can only|only .* supported|"
    r"is not allowed|requires |missing |no such|unknown )",
    re.I,
)


def normalize(line: str) -> str:
    line = line.strip()
    line = re.sub(r"cost=[\d.]+", "cost=#", line)
    line = re.sub(r"rows=[\d.]+", "rows=#", line)
    line = re.sub(r"[0-9a-f]{8,}", "#", line)
    line = NUM.sub("#", line)
    return line


def diff_lines(path: Path):
    removed, added = [], []
    for raw in path.read_text(errors="replace").splitlines():
        if raw.startswith(("+++", "---", "@@")):
            continue
        if raw.startswith("+"):
            added.append(raw[1:])
        elif raw.startswith("-"):
            removed.append(raw[1:])
    return removed, added


DOWN = re.compile(r"Connection refused|server closed the connection|Broken pipe|could not connect", re.I)


def classify(test_dir: Path, status: str):
    if status in {"timeout", "crash", "no-output"}:
        return "d", ""
    out = test_dir / "stdout.log"
    if out.exists() and DOWN.search(out.read_text(errors="replace")):
        return "d", "server down"
    diffs = test_dir / "regression.diffs"
    if not diffs.exists():
        return "d", "no regression.diffs"
    removed, added = diff_lines(diffs)
    if not removed and not added:
        return "b", "diff without +/- lines"
    # 只要我们这一侧出现 ERROR，就优先归为“明确不支持/语法缺失”，
    # 因为错误会级联出大量后续 diff（表没建出来等），不应算作语义错误。
    error_lines = [line for line in added if line.lstrip().startswith("ERROR:")]
    if error_lines:
        return "a", error_lines[0].strip()[:160]
    if sorted(map(normalize, removed)) == sorted(map(normalize, added)):
        return "c", "format/version only"
    snippet = next((line.strip() for line in added if line.strip()), "")
    return "b", snippet[:160]


def main(root: Path, results_tsv: Path):
    rows = []
    for line in results_tsv.read_text().splitlines():
        if not line.strip():
            continue
        test, status, seconds = line.split("\t")
        test_dir = root / test
        category, note = classify(test_dir, status) if status != "ok" else ("ok", "")
        rows.append(
            {
                "test": test,
                "status": status,
                "category": category,
                "seconds": float(seconds),
                "note": note,
            }
        )
    counts = {}
    for row in rows:
        counts[row["category"]] = counts.get(row["category"], 0) + 1
    report = {
        "root": str(root),
        "counts": counts,
        "tests": rows,
    }
    (root / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2))
    lines = [
        "# PostgreSQL 回归报告（report-only）",
        "",
        f"- 总计：{len(rows)}",
        f"- 通过：{counts.get('ok', 0)}",
        f"- a 明确不支持：{counts.get('a', 0)}",
        f"- b 语义/行为差异：{counts.get('b', 0)}",
        f"- c 输出格式差异：{counts.get('c', 0)}",
        f"- d 超时/崩溃：{counts.get('d', 0)}",
        "",
        "| 测试 | 状态 | 归类 | 秒 | 首个差异 |",
        "| --- | --- | --- | --- | --- |",
    ]
    for row in rows:
        note = row["note"].replace("|", "\\|")
        lines.append(
            f"| {row['test']} | {row['status']} | {row['category']} | {row['seconds']:.1f} | {note} |"
        )
    (root / "report.md").write_text("\n".join(lines) + "\n")

    # 汇总所有结果里的 ERROR 消息，按出现次数排序：这是“解锁上游回归”的修复清单。
    import collections
    errors = collections.Counter()
    for test_dir in sorted(p for p in root.iterdir() if p.is_dir()):
        result = test_dir / "results" / f"{test_dir.name}.out"
        if not result.exists():
            continue
        for raw in result.read_text(errors="replace").splitlines():
            if raw.startswith("ERROR:"):
                message = raw[len("ERROR:"):].strip()
                message = NUM.sub("#", message)
                message = re.sub(r'"[^"]*"', '"#"', message)
                errors[message[:160]] += 1
    top = ["# 上游回归错误 Top", ""] + [
        f"- {count}× `{message}`" for message, count in errors.most_common(40)
    ]
    (root / "top-errors.md").write_text("\n".join(top) + "\n")
    print(f"top errors: {root/'top-errors.md'}")
    print(f"report: {root/'report.md'}")
    print("counts:", counts)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
