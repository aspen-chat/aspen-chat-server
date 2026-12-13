ALTER TABLE message DROP COLUMN card;
DROP TABLE plugin_capability;
DROP TABLE plugin_notice;
DROP TABLE plugin_timer;
DROP TABLE plugin_asset;
DELETE FROM channel WHERE ty = 'plugin';
ALTER TABLE channel DROP COLUMN plugin_type;
-- PostgreSQL cannot remove a value from an enum, so the type is rebuilt without it once its
-- channels are gone.
ALTER TYPE channel_type RENAME TO channel_type_old;
CREATE TYPE channel_type AS ENUM ('voice', 'text', 'thread', 'dm', 'group_dm');
ALTER TABLE channel ALTER COLUMN ty TYPE channel_type USING ty::text::channel_type;
DROP TYPE channel_type_old;
