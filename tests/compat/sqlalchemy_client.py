"""compat matrix: SQLAlchemy（连接、DML、元数据 get_table_names / get_columns）"""

import os

from sqlalchemy import create_engine, inspect, text

URL = os.environ["DAYUDB_URL"]

engine = create_engine(URL, future=True)

with engine.begin() as conn:
    conn.execute(text("DROP TABLE IF EXISTS compat_sa"))
    conn.execute(
        text("CREATE TABLE compat_sa (id BIGINT PRIMARY KEY, name TEXT NOT NULL)")
    )
    conn.execute(
        text("INSERT INTO compat_sa VALUES (:id, :name)"),
        {"id": 1, "name": "alice"},
    )

with engine.connect() as conn:
    assert conn.execute(text("SELECT count(*) FROM compat_sa")).scalar() == 1

inspector = inspect(engine)
tables = inspector.get_table_names()
assert "compat_sa" in tables, tables
columns = inspector.get_columns("compat_sa")
assert [column["name"] for column in columns] == ["id", "name"], columns

# 主键/索引元数据（依赖 unnest / generate_subscripts / array_agg）
pk = inspector.get_pk_constraint("compat_sa")
assert pk["constrained_columns"] == ["id"], pk

with engine.begin() as conn:
    conn.execute(text("CREATE INDEX compat_sa_name_idx ON compat_sa (name)"))
indexes = inspector.get_indexes("compat_sa")
assert any(
    index["column_names"] == ["name"] for index in indexes
), indexes

with engine.begin() as conn:
    conn.execute(text("DROP TABLE compat_sa"))

engine.dispose()
print("sqlalchemy ok")
