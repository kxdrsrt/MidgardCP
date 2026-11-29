-- Every master account has a number; its game accounts get the ids of its own block of three in every realm
-- (`first id + 3 * (master_no - 1) + slot`), so they can be told apart and found again in the game database.
CREATE SEQUENCE account_master_no_seq;
ALTER TABLE account ADD COLUMN master_no bigint;
UPDATE account a SET master_no = n.rn FROM (SELECT id, row_number() OVER (ORDER BY created_at, id) AS rn FROM account) n WHERE n.id = a.id;
SELECT setval('account_master_no_seq', COALESCE((SELECT max(master_no) FROM account), 0) + 1, false);
ALTER TABLE account ALTER COLUMN master_no SET DEFAULT nextval('account_master_no_seq');
ALTER TABLE account ALTER COLUMN master_no SET NOT NULL;
CREATE UNIQUE INDEX account_master_no_key ON account (master_no);
