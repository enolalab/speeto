CREATE TABLE jobs (
  id TEXT PRIMARY KEY,
  source TEXT NOT NULL,
  record TEXT NOT NULL
);
CREATE TABLE artifacts (
  digest TEXT PRIMARY KEY,
  bytes INTEGER NOT NULL,
  kind TEXT NOT NULL
);
CREATE TABLE job_artifacts (
  job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
  digest TEXT NOT NULL REFERENCES artifacts(digest),
  kind TEXT NOT NULL,
  PRIMARY KEY(job_id, kind)
);
PRAGMA user_version = 1;
