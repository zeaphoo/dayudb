-- compat matrix: psql 端到端
CREATE TABLE compat_psql (id BIGINT PRIMARY KEY, name TEXT NOT NULL, d DATE);
INSERT INTO compat_psql VALUES (1, 'alice', '2020-01-01'), (2, 'bob', '2020-02-02');
SELECT count(*) FROM compat_psql;
SELECT name FROM compat_psql WHERE d = '2020-01-01';
BEGIN;
UPDATE compat_psql SET name = 'changed';
ROLLBACK;
SELECT name FROM compat_psql WHERE id = 1;
INSERT INTO compat_psql (id, name) VALUES (3, 'carol') RETURNING id;
DELETE FROM compat_psql WHERE id = 3;
SELECT count(*) FROM compat_psql;
