-- A database as the first version left it, with one board and one item.
CREATE TABLE board (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  repo_root TEXT,
  created_at TEXT NOT NULL,
  archived_at TEXT
);
CREATE TABLE item (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES board(id),
  key TEXT NOT NULL,
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  description TEXT,
  acceptance TEXT,
  status TEXT NOT NULL,
  priority INTEGER NOT NULL DEFAULT 3,
  points INTEGER,
  sprint_id INTEGER,
  workspace_id TEXT,
  pane_id TEXT,
  agent_name TEXT,
  blocked_by TEXT,
  labels TEXT,
  external_ref TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT,
  UNIQUE(board_id, key)
);
CREATE TABLE item_event (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  at TEXT NOT NULL,
  kind TEXT NOT NULL,
  from_status TEXT,
  to_status TEXT,
  note TEXT,
  payload_json TEXT
);
CREATE TABLE sprint (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES board(id),
  name TEXT NOT NULL,
  goal TEXT,
  starts_on TEXT NOT NULL,
  ends_on TEXT NOT NULL,
  state TEXT NOT NULL,
  velocity_points INTEGER,
  created_at TEXT NOT NULL,
  closed_at TEXT
);
INSERT INTO board (slug, name, created_at)
  VALUES ('demo', 'Demo', '2026-12-10T00:00:00Z');
INSERT INTO item (board_id, key, kind, title, status, created_at, updated_at)
  VALUES (1, 'S-1', 'task', 'old item', 'ready',
          '2026-12-10T00:00:00Z', '2026-12-10T00:00:00Z');
PRAGMA user_version = 1;
