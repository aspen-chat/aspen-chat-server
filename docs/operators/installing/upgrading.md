# Upgrading

## Steps

1. Build the new binaries and web client.
2. Check that the database is still a PostgreSQL the release supports ([Step 1](1-services.md)), and
   upgrade it first when it is not: a migration fails on what an older version lacks.
3. Run `aspen-migrate up`.
4. Restart the API servers, then the voice servers, one right after the other. Calls on a voice
   server that restarts end, and their clients rejoin on their own. Each API server names the build
   it runs at [`GET /api/v1/meta/version`](4-api-server.md#what-the-server-says-of-itself). A voice
   server checks join tokens only with the algorithm its own release signs them with (ML-DSA-44), so
   while an API server and a voice server of releases that sign differently both run, the voice
   server refuses joins, telling the client that the token's signature does not match or that its
   key is unknown; people already in a call stay in it.
5. Restart the API servers, then the voice servers. Calls on a voice server that restarts end, and
   their clients rejoin on their own. >>>>>>> schema-endpoint
6. Copy the new web client over the old on each API server (see
   [Releasing a new web client](5-web-client.md#releasing-a-new-web-client)).

People's event streams reconnect by themselves when an API server restarts, and pick up exactly
where they left off.
