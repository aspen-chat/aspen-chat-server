-- Join tokens are signed with ML-DSA-44, whose key is the `joinTokensMlDsa44` secret, made by the
-- first API server to start that lacks it (`app::server_secret::JoinTokenKey`). The `joinTokens`
-- secret is an Ed25519 key, which nothing reads; it is removed so no copy of the database keeps
-- a key that signs nothing.
DELETE FROM server_secret WHERE name = 'joinTokens';
