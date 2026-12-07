-- A bulk ban as its banner's apps follow it (`app::bulk_ban`): whom it bans from (a community,
-- or the deployment when `community` is null), how many accounts it names, and how far its job,
-- the `bulkBan` job keyed by its id, has come. `status` is `wire::bulk_ban::BulkBanStatus`'s
-- name. Swept by `sweepExpired` a week after it was made, once its job is gone.
CREATE TABLE bulk_ban (
    id UUID PRIMARY KEY,
    banned_by UUID NOT NULL REFERENCES "user" (id) ON DELETE CASCADE,
    community UUID REFERENCES community (id) ON DELETE CASCADE,
    total INTEGER NOT NULL,
    banned INTEGER NOT NULL DEFAULT 0,
    skipped INTEGER NOT NULL DEFAULT 0,
    deleted_messages INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL
);
CREATE INDEX bulk_ban_banned_by ON bulk_ban (banned_by);
CREATE INDEX bulk_ban_community ON bulk_ban (community) WHERE community IS NOT NULL;

-- A community's members by when they joined, which a bulk ban's preview walks a window of, in
-- the order of its cursor.
CREATE INDEX community_user_by_joined ON community_user (community, joined_at, "user");

-- Accounts by when they were made, with the id that breaks ties, which a bulk ban from the
-- deployment walks a window of in the order of its cursor; the totals' count of accounts made
-- since a time reads its leading column.
DROP INDEX user_created;
CREATE INDEX user_created ON "user" (created_at, id) WHERE NOT system;
