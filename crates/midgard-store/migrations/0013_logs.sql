-- Log viewer: `logs.view` (item, zeny, cash, MVP, command, NPC, branch, login and feeding logs) for game masters;
-- `logs.chat` (private messages) stays with administrators.
INSERT INTO role_permission (role_id, permission) VALUES ('gm', 'logs.view');
