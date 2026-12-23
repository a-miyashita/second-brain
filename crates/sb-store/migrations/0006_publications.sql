-- ADR-0025: digests sent to a destination. One slot per kind, local day and sink.
-- Holds no message text.
CREATE TABLE publications (
  id           INTEGER PRIMARY KEY,
  kind         TEXT NOT NULL,
  local_date   TEXT NOT NULL,
  sink         TEXT NOT NULL,
  status       TEXT NOT NULL,
  attempts     INTEGER NOT NULL DEFAULT 1,
  external_ref TEXT,
  item_count   INTEGER NOT NULL DEFAULT 0,
  error        TEXT,
  started_at   TEXT NOT NULL,
  finished_at  TEXT,
  UNIQUE (kind, local_date, sink)
);
