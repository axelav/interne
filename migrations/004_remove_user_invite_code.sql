-- no-transaction
-- The UNIQUE constraint on invite_code requires rebuilding users. Disable FK
-- actions outside the transaction so dropping the old table cannot cascade.
PRAGMA foreign_keys = OFF;
BEGIN IMMEDIATE;

CREATE TABLE new_users (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    email TEXT UNIQUE,
    github_user_id TEXT UNIQUE,
    github_login TEXT,
    auth_version INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT INTO new_users (
    id, name, email, github_user_id, github_login, auth_version, created_at, updated_at
)
SELECT
    id, name, email, github_user_id, github_login, auth_version, created_at, updated_at
FROM users;

DROP TABLE users;
ALTER TABLE new_users RENAME TO users;

COMMIT;
PRAGMA foreign_keys = ON;
