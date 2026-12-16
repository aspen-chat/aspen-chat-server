-- Whether a participant is speaking now, as their voice server's speaking reports say, so a read
-- of a call shows who speaks without waiting for their next change.
ALTER TABLE voice_participant ADD COLUMN speaking BOOLEAN NOT NULL DEFAULT false;

-- Speaking reports about someone not yet recorded in a call: they travel lanes of their own, and
-- may be applied before the join they follow, the call's start too. The join takes its
-- participant's row and starts them speaking as it says, if it came from the call's own voice
-- server and channel and is younger than `app::voice::sessions::EARLY_SPEAKING_KEPT`; the voice
-- reaper deletes the rest once older (`clear_early_speaking`). No foreign keys: the call it is
-- about may not be recorded yet, or ever.
CREATE TABLE voice_speaking_early (
    session UUID NOT NULL,
    "user" UUID NOT NULL,
    voice_server UUID NOT NULL,
    channel UUID NOT NULL,
    speaking BOOLEAN NOT NULL,
    reported_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (session, "user")
);
CREATE INDEX voice_speaking_early_reported_at ON voice_speaking_early (reported_at);
