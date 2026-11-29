"""compat matrix: asyncpg（二进制参数 / 文本参数 / 事务）"""

import asyncio
import os

import asyncpg

URL = os.environ["DAYUDB_URL_PLAIN"]


async def main() -> None:
    conn = await asyncpg.connect(dsn=URL, timeout=10)
    await conn.execute("DROP TABLE IF EXISTS compat_async")
    await conn.execute(
        "CREATE TABLE compat_async (id BIGINT PRIMARY KEY, name TEXT NOT NULL)"
    )
    await conn.execute("INSERT INTO compat_async VALUES ($1, $2)", 1, "alice")

    async with conn.transaction():
        await conn.execute("INSERT INTO compat_async VALUES ($1, $2)", 2, "bob")

    name = await conn.fetchval("SELECT name FROM compat_async WHERE id = $1", 1)
    assert name == "alice", name
    count = await conn.fetchval("SELECT count(*) FROM compat_async")
    assert count == 2, count

    # 事务回滚
    try:
        async with conn.transaction():
            await conn.execute("INSERT INTO compat_async VALUES ($1, $2)", 3, "carol")
            raise RuntimeError("rollback")
    except RuntimeError:
        pass
    count = await conn.fetchval("SELECT count(*) FROM compat_async")
    assert count == 2, count

    await conn.execute("DROP TABLE compat_async")
    await conn.close()


asyncio.run(main())
print("asyncpg ok")
