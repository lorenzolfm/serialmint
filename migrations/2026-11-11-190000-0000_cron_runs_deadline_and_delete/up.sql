-- A run's deadline is its start plus the cron's timeout, of a day at most:
-- db::queries::cron_runs::Timeout and TIMEOUT_MAX. A run past its deadline, by OVERDUE_AFTER, is a
-- dead pod's, which the next claim closes, so a deadline further out, or 'infinity', which
-- cron_runs_deadline_after_start takes, would hold the key closed for as long after its pod died,
-- and the cron would run no more, with nothing to say so. Of hours, not of a day, which a time
-- zone's change of offset would lengthen. No run breaks it: the code gives a timeout of a day at
-- most, and cron_runs_finish_once lets no deadline change.
ALTER TABLE cron_runs ADD CONSTRAINT cron_runs_deadline_max
  CHECK (deadline <= started_at + INTERVAL '24 hours');

-- An open run is not deleted, nor truncated: its row is what holds its key to one run at a time,
-- through cron_runs_one_open, while its job may run still, so without it the next slot's claim
-- would start a second run beside the first, and the end that the first's pod writes would find no
-- run to end. A finished run is deleted as the prune does. It doesn't hold against the owner
-- disabling it. What it can't hold is an open run ended by another writer while its pod lives,
-- which no trigger can tell from the pod's own end: see the trigger's comment.
CREATE FUNCTION cron_runs_delete_finished() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    IF OLD.finished_at IS NOT NULL THEN
      RETURN OLD;
    END IF;
  ELSIF NOT EXISTS (SELECT FROM cron_runs WHERE finished_at IS NULL) THEN
    RETURN NULL;
  END IF;
  RAISE EXCEPTION 'a cron run is deleted only once it has finished'
    USING ERRCODE = 'check_violation', CONSTRAINT = 'cron_runs_delete_finished';
END
$$;

CREATE TRIGGER cron_runs_delete_finished BEFORE DELETE ON cron_runs
  FOR EACH ROW EXECUTE FUNCTION cron_runs_delete_finished();

CREATE TRIGGER cron_runs_truncate_finished BEFORE TRUNCATE ON cron_runs
  FOR EACH STATEMENT EXECUTE FUNCTION cron_runs_delete_finished();

COMMENT ON TRIGGER cron_runs_delete_finished ON cron_runs IS
  'An open run is not deleted. To unblock a cron whose pod is gone, end its run: UPDATE cron_runs '
  'SET finished_at = now(), outcome = ''interrupted'' WHERE key = ... AND finished_at IS NULL. '
  'Only once its pod is known gone: a live pod runs its job on, beside the next slot''s.';

COMMENT ON TRIGGER cron_runs_truncate_finished ON cron_runs IS
  'cron_runs is not truncated while a run is open, as cron_runs_delete_finished says.';
