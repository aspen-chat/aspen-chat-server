DROP INDEX user_created;
CREATE INDEX user_created ON "user" (created_at) WHERE NOT system;
DROP INDEX community_user_by_joined;
DROP TABLE bulk_ban;
