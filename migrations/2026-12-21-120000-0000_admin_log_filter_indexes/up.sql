CREATE INDEX admin_logs_by_method ON admin_logs (method, id);

CREATE INDEX admin_logs_by_at ON admin_logs (at, id);

CREATE INDEX admin_log_answers_by_code ON admin_log_answers (code, admin_log_id);
