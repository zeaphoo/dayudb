// compat matrix: node-postgres（连接、参数化查询、类型解码）
const { Client } = require("pg");

async function main() {
  const url = process.argv[2];
  const client = new Client({ connectionString: url });
  await client.connect();

  await client.query("DROP TABLE IF EXISTS compat_node");
  await client.query(
    "CREATE TABLE compat_node (id BIGINT PRIMARY KEY, name TEXT NOT NULL, d DATE)"
  );
  await client.query(
    "INSERT INTO compat_node VALUES ($1, $2, $3)",
    [1, "alice", "2020-01-01"]
  );

  const one = await client.query("SELECT name FROM compat_node WHERE id = $1", [1]);
  if (one.rows[0].name !== "alice") {
    throw new Error(`unexpected row: ${JSON.stringify(one.rows[0])}`);
  }

  const all = await client.query("SELECT id, name FROM compat_node ORDER BY id");
  if (all.rows.length !== 1) {
    throw new Error(`unexpected row count: ${all.rows.length}`);
  }

  await client.query("DROP TABLE compat_node");
  await client.end();
  console.log("node ok");
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
