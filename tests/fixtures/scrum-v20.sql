-- A database as herdr-scrum 0.3.0 left it, with schema v20 and fictional content.
--
-- How it was made: the schema was built from `git show v0.3.0:src/store/migrations.rs`
-- by applying the migrations for versions 1 through 20 in order, with the same
-- `widen_check` table rebuilds that v0.3.0 runs for `item.kind` (v17) and
-- `sprint.state` (v19). The rows below are invented for tests, not taken from a
-- real board. They cover two boards, closed/active/cancelled sprints, every item
-- status and kind, parent/child links, dependencies, labels, archived items,
-- review and finalize rounds in every state, Definition of Done checks, events,
-- daily sprint snapshots, Product Goals and Facilitator marks.
--
-- Load it with `Connection::execute_batch(include_str!(".../scrum-v20.sql"))`.

-- table board
CREATE TABLE board (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  repo_root TEXT,
  created_at TEXT NOT NULL,
  archived_at TEXT
, workspace_id TEXT);

-- table item_event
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

-- index idx_event_item
CREATE INDEX idx_event_item ON item_event(item_id, id);

-- table item_dependency
CREATE TABLE item_dependency (
  blocker_id INTEGER NOT NULL REFERENCES item(id),
  blocked_id INTEGER NOT NULL REFERENCES item(id),
  created_at TEXT NOT NULL,
  PRIMARY KEY (blocker_id, blocked_id),
  CHECK (blocker_id <> blocked_id)
);

-- index idx_dependency_blocked
CREATE INDEX idx_dependency_blocked ON item_dependency(blocked_id);

-- table sprint_snapshot
CREATE TABLE sprint_snapshot (
  sprint_id INTEGER NOT NULL REFERENCES sprint(id),
  day TEXT NOT NULL,
  remaining_points INTEGER NOT NULL,
  done_points INTEGER NOT NULL,
  PRIMARY KEY (sprint_id, day)
);

-- table item_review
CREATE TABLE item_review (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  reviewer_agent TEXT NOT NULL,
  reviewer_pane TEXT,
  reviewer_workspace TEXT,
  reviewer_tab TEXT,
  token TEXT NOT NULL,
  base_ref TEXT,
  head_ref TEXT,
  requested_at TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending'
    CHECK(state IN ('pending','approved','rejected','cancelled')),
  note TEXT,
  finished_at TEXT
, superseded_at TEXT, dod_json TEXT);

-- index idx_review_item
CREATE INDEX idx_review_item ON item_review(item_id, id);

-- index one_pending_review
CREATE UNIQUE INDEX one_pending_review
  ON item_review(item_id) WHERE state = 'pending';

-- table item_finalize
CREATE TABLE item_finalize (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  agent TEXT NOT NULL,
  pane_id TEXT,
  workspace_id TEXT,
  tab_id TEXT,
  token TEXT NOT NULL,
  base_ref TEXT,
  head_ref TEXT,
  worktree_path TEXT,
  source_checkout TEXT,
  requested_at TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending'
    CHECK(state IN ('pending','completed','failed','cancelled')),
  note TEXT,
  finished_at TEXT
, superseded_at TEXT, merge_commit TEXT);

-- index idx_finalize_item
CREATE INDEX idx_finalize_item ON item_finalize(item_id, id);

-- index one_pending_finalize
CREATE UNIQUE INDEX one_pending_finalize
  ON item_finalize(item_id) WHERE state = 'pending';

-- table item
CREATE TABLE "item" (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES board(id),
  key TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('story','task','bug','spike','improvement')),
  title TEXT NOT NULL,
  description TEXT,
  acceptance TEXT,
  status TEXT NOT NULL CHECK(status IN ('backlog','ready','in_progress','blocked','review','done','cancelled')),
  priority INTEGER NOT NULL DEFAULT 3,
  points INTEGER,
  sprint_id INTEGER REFERENCES sprint(id),
  workspace_id TEXT,
  pane_id TEXT,
  agent_name TEXT,
  blocked_by TEXT CHECK(blocked_by IN ('agent','human')),
  labels TEXT,
  external_ref TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT, tab_id TEXT, awaiting_agent_work INTEGER NOT NULL DEFAULT 0, archived_at TEXT, rank INTEGER NOT NULL DEFAULT 0, parent_id INTEGER REFERENCES item(id), due_on TEXT, estimate_minutes INTEGER, spent_minutes INTEGER, goal_item INTEGER NOT NULL DEFAULT 0,
  UNIQUE(board_id, key)
);

-- index idx_item_board_status
CREATE INDEX idx_item_board_status ON item(board_id, status);

-- index idx_item_sprint
CREATE INDEX idx_item_sprint ON item(sprint_id);

-- index idx_item_parent
CREATE INDEX idx_item_parent ON item(parent_id);

-- table product_goal
CREATE TABLE product_goal (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES board(id),
  text TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'active'
    CHECK(state IN ('active','achieved','abandoned')),
  created_at TEXT NOT NULL,
  closed_at TEXT,
  note TEXT
);

-- index one_active_product_goal
CREATE UNIQUE INDEX one_active_product_goal
  ON product_goal(board_id) WHERE state = 'active';

-- table sprint
CREATE TABLE "sprint" (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES board(id),
  name TEXT NOT NULL,
  goal TEXT,
  starts_on TEXT NOT NULL,
  ends_on TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('planned','active','closed','cancelled')),
  velocity_points INTEGER,
  created_at TEXT NOT NULL,
  closed_at TEXT
, requirements_path TEXT, capacity_points INTEGER, committed_points INTEGER, goal_met TEXT CHECK(goal_met IN ('yes','partial','no')), goal_note TEXT, goal_items_done INTEGER, goal_items_total INTEGER, cancel_reason TEXT, scope_added_points INTEGER, scope_removed_points INTEGER, review_held_at TEXT, retro_held_at TEXT);

-- index one_active_sprint
CREATE UNIQUE INDEX one_active_sprint
  ON sprint(board_id) WHERE state = 'active';

-- table facilitator_mark
CREATE TABLE facilitator_mark (
  board_id INTEGER NOT NULL REFERENCES board(id),
  key TEXT NOT NULL,
  value TEXT NOT NULL,
  at TEXT NOT NULL,
  PRIMARY KEY (board_id, key)
);

-- rows

-- board: 2 row(s)
INSERT INTO board (id, slug, name, repo_root, created_at, archived_at, workspace_id) VALUES (1, 'demo', 'Demo Board', '/srv/demo', '2026-01-05T09:00:00Z', NULL, 'w1');
INSERT INTO board (id, slug, name, repo_root, created_at, archived_at, workspace_id) VALUES (2, 'atlas', 'Atlas Board', '/srv/atlas', '2026-02-01T08:30:00Z', NULL, 'w9');

-- sprint: 4 row(s)
INSERT INTO sprint (id, board_id, name, goal, starts_on, ends_on, state, velocity_points, created_at, closed_at, requirements_path, capacity_points, committed_points, goal_met, goal_note, goal_items_done, goal_items_total, cancel_reason, scope_added_points, scope_removed_points, review_held_at, retro_held_at) VALUES (1, 1, 'Sprint 1 - Foundations', 'First usable board', '2026-01-05', '2026-01-19', 'closed', 10, '2026-01-05T09:05:00Z', '2026-01-19T17:00:00Z', 'docs/requirements/sprint-1.md', 20, 16, 'yes', 'All goal items delivered', 2, 2, NULL, 0, 0, '2026-01-19T15:00:00Z', '2026-01-19T16:00:00Z');
INSERT INTO sprint (id, board_id, name, goal, starts_on, ends_on, state, velocity_points, created_at, closed_at, requirements_path, capacity_points, committed_points, goal_met, goal_note, goal_items_done, goal_items_total, cancel_reason, scope_added_points, scope_removed_points, review_held_at, retro_held_at) VALUES (2, 1, 'Sprint 2 - Polish', 'Smooth daily use', '2026-01-20', '2026-02-03', 'active', NULL, '2026-01-19T17:05:00Z', NULL, 'docs/requirements/sprint-2.md', 18, 14, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
INSERT INTO sprint (id, board_id, name, goal, starts_on, ends_on, state, velocity_points, created_at, closed_at, requirements_path, capacity_points, committed_points, goal_met, goal_note, goal_items_done, goal_items_total, cancel_reason, scope_added_points, scope_removed_points, review_held_at, retro_held_at) VALUES (3, 2, 'Sprint 1 - Sync', 'First sync between machines', '2026-03-02', '2026-03-16', 'active', NULL, '2026-03-01T10:00:00Z', NULL, NULL, 12, 9, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
INSERT INTO sprint (id, board_id, name, goal, starts_on, ends_on, state, velocity_points, created_at, closed_at, requirements_path, capacity_points, committed_points, goal_met, goal_note, goal_items_done, goal_items_total, cancel_reason, scope_added_points, scope_removed_points, review_held_at, retro_held_at) VALUES (4, 2, 'Sprint 0 - Audit', 'Inventory the old board', '2026-02-02', '2026-02-16', 'cancelled', NULL, '2026-02-01T10:00:00Z', '2026-02-05T11:00:00Z', NULL, NULL, 5, NULL, NULL, 0, 1, 'Team focus shifted', 0, 5, NULL, NULL);

-- product_goal: 4 row(s)
INSERT INTO product_goal (id, board_id, text, state, created_at, closed_at, note) VALUES (1, 1, 'Ship a release flow teams can trust', 'achieved', '2026-01-05T09:02:00Z', '2026-01-19T17:10:00Z', 'First goal reached in Sprint 1');
INSERT INTO product_goal (id, board_id, text, state, created_at, closed_at, note) VALUES (2, 1, 'Make daily planning pleasant', 'active', '2026-02-04T09:00:00Z', NULL, NULL);
INSERT INTO product_goal (id, board_id, text, state, created_at, closed_at, note) VALUES (3, 2, 'Unify reports across boards', 'abandoned', '2026-02-01T08:35:00Z', '2026-02-20T12:00:00Z', 'Replaced by the sync goal');
INSERT INTO product_goal (id, board_id, text, state, created_at, closed_at, note) VALUES (4, 2, 'Keep every machine in sync', 'active', '2026-03-02T08:00:00Z', NULL, NULL);

-- item: 19 row(s)
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (1, 1, 'S-1', 'story', 'Board basics', 'Lay out columns, cards and a detail view.', 'A board with columns renders every item status.', 'done', 1, 5, 1, NULL, NULL, NULL, NULL, NULL, '["core","mvp"]', 'GH-101', '2026-01-05T09:10:00Z', '2026-01-14T11:20:00Z', '2026-01-14T11:20:00Z', NULL, 1, NULL, '2026-01-16', 240, 210, 0, 1);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (2, 1, 'S-2', 'task', 'Write setup guide', 'Document the first run on a fresh machine.', 'A new user can set up the board from the guide.', 'done', 2, 3, 1, NULL, NULL, NULL, NULL, NULL, '["docs"]', 'GH-102', '2026-01-05T09:20:00Z', '2026-01-16T16:20:00Z', '2026-01-16T16:20:00Z', NULL, 1, 1, NULL, 120, 95, 0, 1);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (3, 1, 'S-3', 'bug', 'Crash on empty board', 'Opening a board without items panicked.', 'An empty board opens without errors.', 'done', 1, 2, 1, NULL, NULL, NULL, NULL, NULL, '["bug"]', 'GH-103', '2026-01-08T10:00:00Z', '2026-01-13T10:20:00Z', '2026-01-13T10:20:00Z', NULL, 2, NULL, NULL, 60, 50, 0, 1);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (4, 1, 'S-4', 'story', 'Drag cards between columns', 'Move a card to another status with the mouse.', 'Cards follow the pointer and change status on drop.', 'in_progress', 2, 5, 2, 'w1', 'p4', 't4', 'claude', NULL, '["ui","sprint-2"]', 'GH-104', '2026-01-20T09:00:00Z', '2026-01-21T09:01:00Z', NULL, NULL, 1, NULL, '2026-01-30', 300, 120, 0, 1);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (5, 1, 'S-5', 'task', 'Tidy the board header', 'Show the sprint name and progress in the header.', 'The header fits in 80 columns and has labels for buttons.', 'review', 2, 3, 2, 'w1', 'p5', 't5', 'claude', NULL, '["ui"]', 'GH-105', '2026-01-20T09:10:00Z', '2026-01-26T10:00:00Z', NULL, NULL, 1, NULL, NULL, 180, 160, 0, 1);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (6, 1, 'S-6', 'spike', 'Evaluate export formats', 'Compare JSON and Markdown for board export.', 'A short note lists the trade-offs of both formats.', 'ready', 3, 2, 2, NULL, NULL, NULL, NULL, NULL, '["research"]', 'GH-106', '2026-01-20T09:20:00Z', '2026-01-27T09:30:00Z', NULL, NULL, 1, NULL, NULL, 90, 0, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (7, 1, 'S-7', 'task', 'Write import tool', 'Import a Markdown checklist into the product backlog.', 'An unchecked list becomes items in the product backlog.', 'backlog', 3, 3, NULL, NULL, NULL, NULL, NULL, NULL, '["tooling"]', 'GH-110', '2026-01-20T09:30:00Z', '2026-01-20T09:35:00Z', NULL, NULL, 1, NULL, NULL, 180, 0, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (8, 1, 'S-8', 'bug', 'Wrong totals on report', 'Completed points were counted twice.', 'The report counts each Done item once.', 'blocked', 2, 2, 2, 'w1', 'p8', 't8', 'claude', 'human', '["bug","report"]', 'GH-107', '2026-01-20T09:40:00Z', '2026-01-23T11:00:00Z', NULL, NULL, 1, NULL, NULL, 120, 60, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (9, 1, 'S-9', 'task', 'Archive old notes', 'Keep the notebook tidy.', 'Old notes are filed in the archive.', 'cancelled', 3, 1, 1, NULL, NULL, NULL, NULL, NULL, '["cleanup"]', 'GH-108', '2026-01-10T09:00:00Z', '2026-01-12T10:00:00Z', NULL, NULL, 1, NULL, NULL, NULL, NULL, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (10, 1, 'S-10', 'improvement', 'Retro action: trim checklist', 'Remove entries the team no longer uses.', 'The checklist has only entries the team reviews.', 'done', 3, 1, 1, NULL, NULL, NULL, NULL, NULL, '["retro"]', 'GH-109', '2026-01-19T09:00:00Z', '2026-02-01T10:00:00Z', '2026-01-19T13:45:00Z', '2026-02-01T10:00:00Z', 2, NULL, NULL, 30, 25, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (11, 1, 'S-11', 'story', 'Empty state guidance', 'Tell a new user how to add the first item.', 'An empty board explains how to create an item.', 'backlog', 4, 3, NULL, NULL, NULL, NULL, NULL, NULL, '["ux"]', NULL, '2026-01-27T09:00:00Z', '2026-01-27T09:00:00Z', NULL, NULL, 2, NULL, NULL, 90, NULL, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (12, 2, 'A-1', 'story', 'Sync item status between computers', 'Carry item changes through the Hub.', 'A move on one computer appears on the other within a minute.', 'in_progress', 1, 5, 3, 'w9', 'p12', 't12', 'codex', NULL, '["sync","sprint-1"]', 'AT-101', '2026-03-02T09:00:00Z', '2026-03-03T09:01:00Z', NULL, NULL, 1, NULL, '2026-03-14', 360, 150, 0, 1);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (13, 2, 'A-2', 'bug', 'Duplicate event after reconnect', 'Replaying a message recorded an item event twice.', 'Reconnecting does not duplicate events.', 'blocked', 2, 2, 3, 'w9', 'p13', 't12', 'codex', 'agent', '["sync","bug"]', 'AT-102', '2026-03-02T09:10:00Z', '2026-03-04T11:00:00Z', NULL, NULL, 1, NULL, NULL, 120, 45, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (14, 2, 'A-3', 'task', 'Show connection health', 'Show online, offline and reconnecting states.', 'The board shows a reconnect banner while the link is down.', 'review', 2, 3, 3, 'w9', 'p14', 't13', 'codex', NULL, '["ui","sync"]', 'AT-103', '2026-03-02T09:20:00Z', '2026-03-09T10:30:00Z', NULL, NULL, 1, NULL, NULL, 180, 240, 0, 1);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (15, 2, 'A-4', 'story', 'Offline queue', 'Keep local changes until the Hub is reachable.', 'Changes made offline arrive after reconnecting.', 'ready', 3, 5, 3, NULL, NULL, NULL, NULL, NULL, '["sync","later"]', 'AT-104', '2026-03-02T09:30:00Z', '2026-03-10T09:00:00Z', NULL, NULL, 1, 12, NULL, 300, 0, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (16, 2, 'A-5', 'task', 'Write sync docs', 'Explain how two computers share a board.', 'The machines page walks through connecting a second computer.', 'backlog', 3, 2, NULL, NULL, NULL, NULL, NULL, NULL, '["docs"]', NULL, '2026-03-02T09:45:00Z', '2026-03-02T09:50:00Z', NULL, NULL, 1, NULL, NULL, 120, 0, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (17, 2, 'A-6', 'spike', 'Measure sync latency', 'Measure how long a change takes to arrive.', 'A note reports p50 and p95 latency on two machines.', 'done', 3, 2, 3, NULL, NULL, NULL, NULL, NULL, '["research"]', 'AT-105', '2026-03-02T09:55:00Z', '2026-03-04T16:05:00Z', '2026-03-04T16:05:00Z', NULL, 1, NULL, NULL, 60, 55, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (18, 2, 'A-7', 'task', 'Remove legacy retry loop', 'Delete the old polling loop.', 'No code refers to the old loop.', 'cancelled', 3, 2, 4, NULL, NULL, NULL, NULL, NULL, '["cleanup"]', 'AT-106', '2026-02-02T09:00:00Z', '2026-02-04T10:00:00Z', NULL, NULL, 1, NULL, NULL, 60, 0, 0, 0);
INSERT INTO item (id, board_id, key, kind, title, description, acceptance, status, priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels, external_ref, created_at, updated_at, completed_at, archived_at, rank, parent_id, due_on, estimate_minutes, spent_minutes, awaiting_agent_work, goal_item) VALUES (19, 2, 'A-8', 'improvement', 'Add sync failure hints', 'Tell the user what to do when syncing fails.', 'A failed sync names the next step.', 'backlog', 4, 1, 3, NULL, NULL, NULL, NULL, NULL, '["sync","hint"]', NULL, '2026-03-02T10:10:00Z', '2026-03-03T10:00:00Z', NULL, '2026-03-03T10:00:00Z', 1, NULL, NULL, 45, NULL, 0, 0);

-- item_dependency: 3 row(s)
INSERT INTO item_dependency (blocker_id, blocked_id, created_at) VALUES (1, 4, '2026-01-20T09:40:00Z');
INSERT INTO item_dependency (blocker_id, blocked_id, created_at) VALUES (6, 7, '2026-01-20T09:35:00Z');
INSERT INTO item_dependency (blocker_id, blocked_id, created_at) VALUES (12, 16, '2026-03-02T09:50:00Z');

-- sprint_snapshot: 10 row(s)
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (1, '2026-01-05', 16, 0);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (1, '2026-01-08', 11, 5);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (1, '2026-01-12', 6, 10);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (1, '2026-01-15', 3, 13);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (1, '2026-01-19', 0, 16);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (2, '2026-01-20', 14, 0);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (2, '2026-01-27', 11, 3);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (3, '2026-03-02', 9, 0);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (3, '2026-03-05', 7, 2);
INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points) VALUES (4, '2026-02-02', 5, 0);

-- item_review: 10 row(s)
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (1, 1, 'codex', 'rp1', 'rw1', 'rt1', 'tok-r1', 'main', 'refs/heads/item/s-1', '2026-01-14T10:00:00Z', 'approved', 'Looks good', '2026-01-14T11:00:00Z', NULL, '[{"text":"Tests pass","met":true},{"text":"Docs updated","met":true,"note":"README section added"}]');
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (2, 2, 'codex', 'rp2', 'rw1', 'rt2', 'tok-r2', 'main', 'refs/heads/item/s-2', '2026-01-16T15:30:00Z', 'approved', 'Clear steps', '2026-01-16T16:00:00Z', NULL, '[{"text":"Guide follows the item template","met":true}]');
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (3, 3, 'codex', 'rp3', 'rw1', 'rt3', 'tok-r3', 'main', 'refs/heads/item/s-3', '2026-01-13T09:30:00Z', 'approved', 'Regression covered', '2026-01-13T10:00:00Z', NULL, '[{"text":"Regression test added","met":true,"note":"Empty board case covered"}]');
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (4, 5, 'codex', 'rp4', 'rw1', 'rt4', 'tok-r4', 'main', 'refs/heads/item/s-5', '2026-01-24T09:30:00Z', 'rejected', 'Needs error state', '2026-01-24T16:00:00Z', '2026-01-25T13:00:00Z', NULL);
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (5, 5, 'codex', 'rp5', 'rw1', 'rt5', 'tok-r5', 'main', 'refs/heads/item/s-5', '2026-01-26T08:15:00Z', 'approved', 'Header clean', '2026-01-26T08:50:00Z', NULL, '[{"text":"Header renders at 80 columns","met":true},{"text":"Accessibility check","met":true,"note":"aria-label present"}]');
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (6, 10, 'claude', 'rp6', 'rw1', 'rt6', 'tok-r6', 'main', 'refs/heads/item/s-10', '2026-01-19T13:10:00Z', 'approved', 'Short and actionable', '2026-01-19T13:30:00Z', NULL, '[{"text":"Checklist item has an owner","met":true}]');
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (7, 14, 'claude', 'rp7', 'rw9', 'rt7', 'tok-r7', 'main', 'refs/heads/item/a-3', '2026-03-05T09:15:00Z', 'rejected', 'Missing offline state', '2026-03-05T10:00:00Z', '2026-03-06T09:00:00Z', NULL);
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (8, 14, 'claude', 'rp8', 'rw9', 'rt8', 'tok-r8', 'main', 'refs/heads/item/a-3', '2026-03-09T09:20:00Z', 'rejected', 'Still no reconnect banner', '2026-03-09T10:00:00Z', NULL, NULL);
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (9, 14, 'claude', 'rp9', 'rw9', 'rt9', 'tok-r9', 'main', 'refs/heads/item/a-3', '2026-03-09T10:30:00Z', 'pending', NULL, NULL, NULL, NULL);
INSERT INTO item_review (id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, reviewer_tab, token, base_ref, head_ref, requested_at, state, note, finished_at, superseded_at, dod_json) VALUES (10, 17, 'claude', 'rp10', 'rw9', 'rt10', 'tok-r10', 'main', 'refs/heads/item/a-6', '2026-03-04T15:15:00Z', 'approved', 'Numbers reproducible', '2026-03-04T15:45:00Z', NULL, '[{"text":"Latency measured on two machines","met":true,"note":"Numbers in the spike note"}]');

-- item_finalize: 8 row(s)
INSERT INTO item_finalize (id, item_id, agent, pane_id, workspace_id, tab_id, token, base_ref, head_ref, worktree_path, source_checkout, requested_at, state, note, finished_at, superseded_at, merge_commit) VALUES (1, 1, 'codex', 'fp1', 'fw1', 'ft1', 'tok-f1', 'main', 'refs/heads/item/s-1', '/worktrees/s-1', '/srv/demo', '2026-01-14T11:05:00Z', 'completed', 'Merged cleanly', '2026-01-14T11:20:00Z', NULL, 'a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0');
INSERT INTO item_finalize (id, item_id, agent, pane_id, workspace_id, tab_id, token, base_ref, head_ref, worktree_path, source_checkout, requested_at, state, note, finished_at, superseded_at, merge_commit) VALUES (2, 2, 'codex', 'fp2', 'fw1', 'ft2', 'tok-f2', 'main', 'refs/heads/item/s-2', '/worktrees/s-2', '/srv/demo', '2026-01-16T16:05:00Z', 'completed', 'Merged', '2026-01-16T16:20:00Z', NULL, 'b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1');
INSERT INTO item_finalize (id, item_id, agent, pane_id, workspace_id, tab_id, token, base_ref, head_ref, worktree_path, source_checkout, requested_at, state, note, finished_at, superseded_at, merge_commit) VALUES (3, 3, 'codex', 'fp3', 'fw1', 'ft3', 'tok-f3', 'main', 'refs/heads/item/s-3', '/worktrees/s-3', '/srv/demo', '2026-01-13T10:05:00Z', 'completed', 'Merged', '2026-01-13T10:20:00Z', NULL, 'c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2');
INSERT INTO item_finalize (id, item_id, agent, pane_id, workspace_id, tab_id, token, base_ref, head_ref, worktree_path, source_checkout, requested_at, state, note, finished_at, superseded_at, merge_commit) VALUES (4, 5, 'codex', 'fp4', 'fw1', 'ft4', 'tok-f4', 'main', 'refs/heads/item/s-5', '/worktrees/s-5', '/srv/demo', '2026-01-26T09:00:00Z', 'failed', 'Merge conflict in header', '2026-01-26T09:10:00Z', NULL, NULL);
INSERT INTO item_finalize (id, item_id, agent, pane_id, workspace_id, tab_id, token, base_ref, head_ref, worktree_path, source_checkout, requested_at, state, note, finished_at, superseded_at, merge_commit) VALUES (5, 5, 'codex', 'fp5', 'fw1', 'ft5', 'tok-f5', 'main', 'refs/heads/item/s-5', '/worktrees/s-5', '/srv/demo', '2026-01-26T10:00:00Z', 'pending', NULL, NULL, NULL, NULL);
INSERT INTO item_finalize (id, item_id, agent, pane_id, workspace_id, tab_id, token, base_ref, head_ref, worktree_path, source_checkout, requested_at, state, note, finished_at, superseded_at, merge_commit) VALUES (6, 10, 'codex', 'fp6', 'fw1', 'ft6', 'tok-f6', 'main', 'refs/heads/item/s-10', '/worktrees/s-10', '/srv/demo', '2026-01-19T13:35:00Z', 'completed', 'Merged', '2026-01-19T13:45:00Z', NULL, 'd4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3');
INSERT INTO item_finalize (id, item_id, agent, pane_id, workspace_id, tab_id, token, base_ref, head_ref, worktree_path, source_checkout, requested_at, state, note, finished_at, superseded_at, merge_commit) VALUES (7, 14, 'codex', 'fp7', 'fw9', 'ft7', 'tok-f7', 'main', 'refs/heads/item/a-3', '/worktrees/a-3', '/srv/atlas', '2026-03-05T10:30:00Z', 'failed', 'Checks failed: lint', '2026-03-05T11:00:00Z', '2026-03-06T09:00:00Z', NULL);
INSERT INTO item_finalize (id, item_id, agent, pane_id, workspace_id, tab_id, token, base_ref, head_ref, worktree_path, source_checkout, requested_at, state, note, finished_at, superseded_at, merge_commit) VALUES (8, 17, 'codex', 'fp8', 'fw9', 'ft8', 'tok-f8', 'main', 'refs/heads/item/a-6', '/worktrees/a-6', '/srv/atlas', '2026-03-04T15:50:00Z', 'completed', 'Merged', '2026-03-04T16:05:00Z', NULL, 'e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4');

-- item_event: 132 row(s)
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (1, 1, '2026-01-05T09:10:00Z', 'created', NULL, 'backlog', 'Board basics', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (2, 1, '2026-01-05T09:15:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Foundations', '{"sprint_id":1}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (3, 2, '2026-01-05T09:20:00Z', 'created', NULL, 'backlog', 'Write setup guide', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (4, 2, '2026-01-05T09:25:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Foundations', '{"sprint_id":1}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (5, 2, '2026-01-05T09:26:00Z', 'parent_changed', NULL, NULL, 'parent S-1', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (6, 1, '2026-01-06T09:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (7, 1, '2026-01-06T09:30:00Z', 'started', 'ready', 'in_progress', 'claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (8, 1, '2026-01-06T09:31:00Z', 'linked', NULL, NULL, 'workspace/pane/agent link updated', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (9, 2, '2026-01-07T09:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (10, 2, '2026-01-07T09:10:00Z', 'started', 'ready', 'in_progress', 'claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (11, 3, '2026-01-08T10:00:00Z', 'created', NULL, 'backlog', 'Crash on empty board', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (12, 3, '2026-01-08T10:05:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Foundations', '{"sprint_id":1}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (13, 3, '2026-01-08T11:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (14, 3, '2026-01-08T11:10:00Z', 'started', 'ready', 'in_progress', 'claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (15, 9, '2026-01-10T09:00:00Z', 'created', NULL, 'backlog', 'Archive old notes', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (16, 9, '2026-01-10T09:05:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Foundations', '{"sprint_id":1}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (17, 9, '2026-01-12T10:00:00Z', 'moved', 'backlog', 'cancelled', 'Duplicate of cleanup', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (18, 3, '2026-01-13T09:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (19, 3, '2026-01-13T09:30:00Z', 'review_requested', 'review', 'review', 'reviewer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (20, 3, '2026-01-13T09:40:00Z', 'dod_checked', NULL, NULL, '1/1 DoD checks passed', '[{"text":"Regression test added","command":"cargo test","passed":true,"exit_code":0,"output":"1 passed"}]');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (21, 3, '2026-01-13T10:00:00Z', 'review_approved', 'review', 'review', 'reviewer codex: Regression covered', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (22, 3, '2026-01-13T10:05:00Z', 'finalize_requested', 'review', 'review', 'finalizer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (23, 3, '2026-01-13T10:20:00Z', 'finalized', 'review', 'done', 'finalizer codex: Merged', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (24, 1, '2026-01-14T09:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (25, 1, '2026-01-14T10:00:00Z', 'review_requested', 'review', 'review', 'reviewer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (26, 1, '2026-01-14T10:20:00Z', 'dod_checked', NULL, NULL, '2/2 DoD checks passed', '[{"text":"Tests pass","command":"cargo test","passed":true,"exit_code":0,"output":"2 passed"},{"text":"Docs updated","command":"scripts/check-docs.sh","passed":true,"exit_code":0,"output":"all links ok"}]');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (27, 1, '2026-01-14T11:00:00Z', 'review_approved', 'review', 'review', 'reviewer codex: Looks good', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (28, 1, '2026-01-14T11:05:00Z', 'finalize_requested', 'review', 'review', 'finalizer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (29, 1, '2026-01-14T11:20:00Z', 'finalized', 'review', 'done', 'finalizer codex: Merged cleanly', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (30, 2, '2026-01-16T15:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (31, 2, '2026-01-16T15:30:00Z', 'review_requested', 'review', 'review', 'reviewer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (32, 2, '2026-01-16T15:40:00Z', 'dod_checked', NULL, NULL, '1/1 DoD checks passed', '[{"text":"Guide follows the item template","command":"scripts/check-docs.sh","passed":true,"exit_code":0,"output":"ok"}]');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (33, 2, '2026-01-16T16:00:00Z', 'review_approved', 'review', 'review', 'reviewer codex: Clear steps', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (34, 2, '2026-01-16T16:05:00Z', 'finalize_requested', 'review', 'review', 'finalizer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (35, 2, '2026-01-16T16:20:00Z', 'finalized', 'review', 'done', 'finalizer codex: Merged', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (36, 10, '2026-01-19T09:00:00Z', 'created', NULL, 'backlog', 'Retro action: trim checklist', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (37, 10, '2026-01-19T09:05:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Foundations', '{"sprint_id":1}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (38, 10, '2026-01-19T09:10:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (39, 10, '2026-01-19T09:20:00Z', 'started', 'ready', 'in_progress', 'codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (40, 10, '2026-01-19T13:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (41, 10, '2026-01-19T13:10:00Z', 'review_requested', 'review', 'review', 'reviewer claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (42, 10, '2026-01-19T13:20:00Z', 'dod_checked', NULL, NULL, '1/1 DoD checks passed', '[{"text":"Checklist item has an owner","command":"scripts/check-retro.sh","passed":true,"exit_code":0,"output":"ok"}]');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (43, 10, '2026-01-19T13:30:00Z', 'review_approved', 'review', 'review', 'reviewer claude: Short and actionable', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (44, 10, '2026-01-19T13:35:00Z', 'finalize_requested', 'review', 'review', 'finalizer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (45, 10, '2026-01-19T13:45:00Z', 'finalized', 'review', 'done', 'finalizer codex: Merged', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (46, 4, '2026-01-20T09:00:00Z', 'created', NULL, 'backlog', 'Drag cards between columns', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (47, 4, '2026-01-20T09:05:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 2 - Polish', '{"sprint_id":2}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (48, 5, '2026-01-20T09:10:00Z', 'created', NULL, 'backlog', 'Tidy the board header', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (49, 5, '2026-01-20T09:15:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 2 - Polish', '{"sprint_id":2}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (50, 6, '2026-01-20T09:20:00Z', 'created', NULL, 'backlog', 'Evaluate export formats', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (51, 6, '2026-01-20T09:25:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 2 - Polish', '{"sprint_id":2}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (52, 4, '2026-01-20T09:30:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (53, 7, '2026-01-20T09:30:00Z', 'created', NULL, 'backlog', 'Write import tool', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (54, 7, '2026-01-20T09:35:00Z', 'dependency_added', NULL, NULL, 'blocked by S-6', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (55, 4, '2026-01-20T09:40:00Z', 'dependency_added', NULL, NULL, 'blocked by S-1', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (56, 8, '2026-01-20T09:40:00Z', 'created', NULL, 'backlog', 'Wrong totals on report', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (57, 8, '2026-01-20T09:45:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 2 - Polish', '{"sprint_id":2}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (58, 4, '2026-01-21T09:00:00Z', 'started', 'ready', 'in_progress', 'claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (59, 4, '2026-01-21T09:01:00Z', 'linked', NULL, NULL, 'workspace/pane/agent link updated', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (60, 5, '2026-01-22T09:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (61, 5, '2026-01-22T09:10:00Z', 'started', 'ready', 'in_progress', 'claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (62, 5, '2026-01-22T09:11:00Z', 'linked', NULL, NULL, 'workspace/pane/agent link updated', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (63, 8, '2026-01-23T09:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (64, 8, '2026-01-23T09:10:00Z', 'started', 'ready', 'in_progress', 'claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (65, 8, '2026-01-23T09:11:00Z', 'linked', NULL, NULL, 'workspace/pane/agent link updated', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (66, 8, '2026-01-23T11:00:00Z', 'blocked', 'in_progress', 'blocked', 'Waiting for report spec', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (67, 5, '2026-01-24T09:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (68, 5, '2026-01-24T09:30:00Z', 'review_requested', 'review', 'review', 'reviewer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (69, 5, '2026-01-24T10:00:00Z', 'dod_checked', NULL, NULL, '1/2 DoD checks passed; failed: Accessibility check', '[{"text":"Header renders at 80 columns","command":"cargo test board::header","passed":true,"exit_code":0,"output":"ok"},{"text":"Accessibility check","command":"scripts/check-a11y.sh","passed":false,"exit_code":1,"output":"missing aria-label on button"}]');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (70, 5, '2026-01-24T16:00:00Z', 'review_rejected', 'review', 'review', 'reviewer codex: Needs error state', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (71, 5, '2026-01-25T13:00:00Z', 'moved', 'review', 'in_progress', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (72, 5, '2026-01-26T08:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (73, 5, '2026-01-26T08:15:00Z', 'review_requested', 'review', 'review', 'reviewer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (74, 5, '2026-01-26T08:40:00Z', 'dod_checked', NULL, NULL, '2/2 DoD checks passed', '[{"text":"Header renders at 80 columns","command":"cargo test board::header","passed":true,"exit_code":0,"output":"ok"},{"text":"Accessibility check","command":"scripts/check-a11y.sh","passed":true,"exit_code":0,"output":"ok"}]');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (75, 5, '2026-01-26T08:50:00Z', 'review_approved', 'review', 'review', 'reviewer codex: Header clean', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (76, 5, '2026-01-26T09:00:00Z', 'finalize_requested', 'review', 'review', 'finalizer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (77, 5, '2026-01-26T09:10:00Z', 'finalize_failed', 'review', 'review', 'Merge conflict in header', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (78, 5, '2026-01-26T10:00:00Z', 'finalize_requested', 'review', 'review', 'finalizer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (79, 6, '2026-01-27T09:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (80, 11, '2026-01-27T09:00:00Z', 'created', NULL, 'backlog', 'Empty state guidance', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (81, 6, '2026-01-27T09:30:00Z', 'edited', 'ready', 'ready', 'fields updated', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (82, 10, '2026-02-01T10:00:00Z', 'archived', NULL, NULL, 'from done', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (83, 18, '2026-02-02T09:00:00Z', 'created', NULL, 'backlog', 'Remove legacy retry loop', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (84, 18, '2026-02-02T09:05:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 0 - Audit', '{"sprint_id":4}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (85, 18, '2026-02-03T09:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (86, 18, '2026-02-04T10:00:00Z', 'moved', 'ready', 'cancelled', 'No longer needed', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (87, 12, '2026-03-02T09:00:00Z', 'created', NULL, 'backlog', 'Sync item status between computers', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (88, 12, '2026-03-02T09:05:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Sync', '{"sprint_id":3}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (89, 13, '2026-03-02T09:10:00Z', 'created', NULL, 'backlog', 'Duplicate event after reconnect', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (90, 13, '2026-03-02T09:15:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Sync', '{"sprint_id":3}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (91, 12, '2026-03-02T09:20:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (92, 14, '2026-03-02T09:20:00Z', 'created', NULL, 'backlog', 'Show connection health', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (93, 14, '2026-03-02T09:25:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Sync', '{"sprint_id":3}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (94, 13, '2026-03-02T09:30:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (95, 15, '2026-03-02T09:30:00Z', 'created', NULL, 'backlog', 'Offline queue', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (96, 15, '2026-03-02T09:35:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Sync', '{"sprint_id":3}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (97, 15, '2026-03-02T09:40:00Z', 'parent_changed', NULL, NULL, 'parent A-1', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (98, 16, '2026-03-02T09:45:00Z', 'created', NULL, 'backlog', 'Write sync docs', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (99, 16, '2026-03-02T09:50:00Z', 'dependency_added', NULL, NULL, 'blocked by A-1', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (100, 17, '2026-03-02T09:55:00Z', 'created', NULL, 'backlog', 'Measure sync latency', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (101, 14, '2026-03-02T10:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (102, 17, '2026-03-02T10:00:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Sync', '{"sprint_id":3}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (103, 19, '2026-03-02T10:10:00Z', 'created', NULL, 'backlog', 'Add sync failure hints', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (104, 14, '2026-03-02T10:15:00Z', 'started', 'ready', 'in_progress', 'codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (105, 19, '2026-03-02T10:15:00Z', 'added_to_sprint', NULL, NULL, 'Sprint 1 - Sync', '{"sprint_id":3}');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (106, 14, '2026-03-02T10:16:00Z', 'linked', NULL, NULL, 'workspace/pane/agent link updated', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (107, 12, '2026-03-03T09:00:00Z', 'started', 'ready', 'in_progress', 'codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (108, 12, '2026-03-03T09:01:00Z', 'linked', NULL, NULL, 'workspace/pane/agent link updated', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (109, 13, '2026-03-03T10:00:00Z', 'started', 'ready', 'in_progress', 'codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (110, 19, '2026-03-03T10:00:00Z', 'archived', NULL, NULL, 'from backlog', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (111, 13, '2026-03-03T10:01:00Z', 'linked', NULL, NULL, 'workspace/pane/agent link updated', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (112, 17, '2026-03-03T13:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (113, 17, '2026-03-03T13:10:00Z', 'started', 'ready', 'in_progress', 'codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (114, 13, '2026-03-04T11:00:00Z', 'agent_sync', 'in_progress', 'blocked', 'agent blocked', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (115, 17, '2026-03-04T15:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (116, 17, '2026-03-04T15:15:00Z', 'review_requested', 'review', 'review', 'reviewer claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (117, 17, '2026-03-04T15:30:00Z', 'dod_checked', NULL, NULL, '1/1 DoD checks passed', '[{"text":"Latency measured on two machines","command":"scripts/measure.sh","passed":true,"exit_code":0,"output":"p95 180ms"}]');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (118, 17, '2026-03-04T15:45:00Z', 'review_approved', 'review', 'review', 'reviewer claude: Numbers reproducible', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (119, 17, '2026-03-04T15:50:00Z', 'finalize_requested', 'review', 'review', 'finalizer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (120, 17, '2026-03-04T16:05:00Z', 'finalized', 'review', 'done', 'finalizer codex: Merged', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (121, 14, '2026-03-05T09:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (122, 14, '2026-03-05T09:15:00Z', 'review_requested', 'review', 'review', 'reviewer claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (123, 14, '2026-03-05T10:00:00Z', 'review_rejected', 'review', 'review', 'reviewer claude: Missing offline state', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (124, 14, '2026-03-05T10:30:00Z', 'finalize_requested', 'review', 'review', 'finalizer codex', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (125, 14, '2026-03-05T11:00:00Z', 'finalize_failed', 'review', 'review', 'Checks failed: lint', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (126, 14, '2026-03-06T09:00:00Z', 'moved', 'review', 'in_progress', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (127, 14, '2026-03-09T09:00:00Z', 'moved', 'in_progress', 'review', NULL, NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (128, 14, '2026-03-09T09:20:00Z', 'review_requested', 'review', 'review', 'reviewer claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (129, 14, '2026-03-09T09:45:00Z', 'dod_checked', NULL, NULL, '1/2 DoD checks passed; failed: Reconnect banner shown', '[{"text":"Reconnect banner shown","command":"cargo test tui::connection","passed":false,"exit_code":101,"output":"test failed: missing banner"},{"text":"Sync state persists","command":"cargo test store::sync","passed":true,"exit_code":0,"output":"ok"}]');
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (130, 14, '2026-03-09T10:00:00Z', 'review_rejected', 'review', 'review', 'reviewer claude: Still no reconnect banner', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (131, 14, '2026-03-09T10:30:00Z', 'review_requested', 'review', 'review', 'reviewer claude', NULL);
INSERT INTO item_event (id, item_id, at, kind, from_status, to_status, note, payload_json) VALUES (132, 15, '2026-03-10T09:00:00Z', 'moved', 'backlog', 'ready', NULL, NULL);

-- facilitator_mark: 3 row(s)
INSERT INTO facilitator_mark (board_id, key, value, at) VALUES (1, 'sprint_day_2', '2026-01-06', '2026-01-06T09:00:00Z');
INSERT INTO facilitator_mark (board_id, key, value, at) VALUES (1, 'review_due', '2026-01-19', '2026-01-19T09:00:00Z');
INSERT INTO facilitator_mark (board_id, key, value, at) VALUES (2, 'standup_reminded', '2026-03-03', '2026-03-03T09:05:00Z');

PRAGMA user_version = 20;
