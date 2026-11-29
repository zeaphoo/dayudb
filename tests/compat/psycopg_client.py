"""compat matrix: psycopg2 / psycopg3"""

import os
import sys

DSN = os.environ["DAYUDB_DSN"]

try:
    import psycopg2 as driver

    name = "psycopg2"
except ImportError:  # pragma: no cover - 取决于环境
    import psycopg as driver

    name = "psycopg3"


conn = driver.connect(DSN)
conn.autocommit = False
cur = conn.cursor()

cur.execute("DROP TABLE IF EXISTS compat_py")
cur.execute("CREATE TABLE compat_py (id BIGINT PRIMARY KEY, name TEXT NOT NULL)")
cur.execute("INSERT INTO compat_py VALUES (%s, %s)", (1, "alice"))
conn.commit()

# 显式事务回滚
for value in (100, 101, 102):
    cur.execute("INSERT INTO compat_py VALUES (%s, %s)", (value, "temp"))
conn.rollback()
cur.execute("SELECT count(*) FROM compat_py")
assert cur.fetchone()[0] == 1, "rollback did not take effect"

# 参数化查询 + RETURNING
cur.execute("SELECT name FROM compat_py WHERE id = %s", (1,))
assert cur.fetchone()[0] == "alice"
cur.execute("INSERT INTO compat_py VALUES (%s, %s) RETURNING id", (2, "bob"))
assert cur.fetchone()[0] == 2
conn.commit()

# 错误后事务中止，ROLLBACK 恢复
try:
    cur.execute("SELECT * FROM compat_missing")
except driver.Error:
    conn.rollback()
else:
    raise SystemExit("expected an error for missing relation")

cur.execute("SELECT count(*) FROM compat_py")
assert cur.fetchone()[0] == 2
cur.execute("DROP TABLE compat_py")
conn.commit()
cur.close()
conn.close()
print(f"{name} ok")
