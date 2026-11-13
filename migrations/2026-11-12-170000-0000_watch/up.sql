-- The wake-up of a watch: each change of a watched row notifies the channel `watch`, with the
-- watch's topic and the row's key, as `<topic> <key>`, so that each pod's one listener reads the
-- row again for the streams that watch that key, and for no other. A trigger, and no call of the
-- feature's, so that no write of the row can leave it out, an outbox handler's among them. Postgres
-- delivers it at the commit, drops it with a rollback, and folds the identical ones of a
-- transaction into one, so a row that changes twice in one transaction notifies once. It carries
-- the key and never the value, which the listener reads: so it stays far under the 8000 bytes that
-- a payload holds, and says of the row only that it changed. A listener that wasn't listening
-- misses it, so it reads each key that it watches again each time it listens. src/watch.rs says
-- the rest.
--
-- Each table's trigger names its watch's topic and the column of its key, as TG_ARGV, so that the
-- one function serves each table: the topic as src/watch.rs's Topic holds it, lowercase words of
-- letters and digits joined by `-`, of 64 bytes at most, and the key as text, as its Watch::key
-- reads it. The row after the change, or before it for a DELETE. A trigger that
-- names no such column, or a key that is NULL, fails the write, as it would notify nobody.
CREATE FUNCTION watch_notify() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
  key TEXT := COALESCE(to_jsonb(NEW), to_jsonb(OLD)) ->> TG_ARGV[1];
BEGIN
  IF TG_NARGS <> 2 OR TG_ARGV[0] !~ '^[a-z0-9]+(-[a-z0-9]+)*$' OR octet_length(TG_ARGV[0]) > 64
     OR key IS NULL THEN
    RAISE EXCEPTION 'watch_notify takes a topic and the column of a key that is never NULL';
  END IF;
  PERFORM pg_notify('watch', TG_ARGV[0] || ' ' || key);
  RETURN NULL;
END
$$;

-- A sample's watch, src/features/samples.rs's Archival: by its public id, at each change, which is
-- its archive, the one change that samples_archive_once lets through. Not at its INSERT, as no
-- stream watches a sample that isn't there yet.
CREATE TRIGGER samples_watch_notify AFTER UPDATE ON samples
  FOR EACH ROW EXECUTE FUNCTION watch_notify('sample', 'public_id');

COMMENT ON TRIGGER samples_watch_notify ON samples IS
  'Wakes the watches of the sample that changed, by its public id: src/features/samples.rs.';

-- And at the DELETE of a sample that isn't archived, which samples_archive_once doesn't refuse, as
-- a DELETE that an operator writes: the listener's read finds no row, and its watches end, as it is
-- gone, where they would otherwise say that it isn't archived until their idle limit. Not that of
-- an archived sample, as the purge's are: its watches ended as they saw the archive, its last
-- value, so the purge notifies nobody. A TRUNCATE fires no row's trigger, and its watches end at
-- their idle limit.
CREATE TRIGGER samples_watch_notify_delete AFTER DELETE ON samples
  FOR EACH ROW WHEN (OLD.archived_at IS NULL)
  EXECUTE FUNCTION watch_notify('sample', 'public_id');

COMMENT ON TRIGGER samples_watch_notify_delete ON samples IS
  'Ends the watches of a sample deleted before its archive: src/features/samples.rs.';
