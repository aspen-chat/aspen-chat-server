-- The idle reaper's walk (`reap_idle_sessions`): calls alone since before a cutoff. Calls with
-- company, `alone_since` null, are most of a busy deployment's and never read by it.
CREATE INDEX voice_session_alone_since ON voice_session (alone_since)
    WHERE alone_since IS NOT NULL;
