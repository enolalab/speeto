CREATE TABLE IF NOT EXISTS glossaries (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  domain TEXT NOT NULL,
  entries TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
PRAGMA user_version = 2;
