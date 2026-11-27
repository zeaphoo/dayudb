CREATE TABLE pg_regress_t (id BIGINT PRIMARY KEY, name TEXT NOT NULL, age BIGINT DEFAULT 18);
INSERT INTO pg_regress_t (id, name) VALUES (1, 'alice'), (2, 'bob');
SELECT id, name, age FROM pg_regress_t ORDER BY id;
UPDATE pg_regress_t SET age = 20 WHERE id = 2;
SELECT COUNT(*) AS rows, SUM(age) AS total FROM pg_regress_t;
COPY pg_regress_t TO STDOUT;
SELECT column_name, data_type FROM information_schema.columns WHERE table_name = 'pg_regress_t' ORDER BY ordinal_position;
DROP TABLE pg_regress_t;
