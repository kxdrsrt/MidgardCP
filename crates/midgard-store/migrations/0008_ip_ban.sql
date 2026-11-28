-- IP bans in rAthena's ipbanlist (docs/04-security.md §4): Game Masters may, Support may not.
INSERT INTO role_permission (role_id, permission) VALUES ('gm', 'ip.ban');
