-- The `last_report_at` a voice server had when a probe of it went unanswered (a client could not
-- reach it, and neither could the API server over NATS). It is not offered, and its calls are
-- ended, until it reports again, which a later `last_report_at` says: both times are the report
-- stream's, so they are compared on one clock.
ALTER TABLE voice_server ADD COLUMN lost_at_report TIMESTAMPTZ;
