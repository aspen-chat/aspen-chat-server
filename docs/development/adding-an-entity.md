# Adding an entity

The steps for a new record type, from its table to its schemas. A new request to change a record
that already exists starts at step 2: its record belongs in `message_enum.rs` too, whether or not
clients hear of it through the stream. Each step's rules are in `AGENTS.md` (the REST API rules,
Layers, the standards); [`message_gen`](message-gen.md) explains the annotations of step 2.

1. **Create a migration**:
   - Scaffold with `cargo run -p aspen-migrate -- new <slug>`. This creates a
     `migrate/src/migrations/m<ts>_<slug>/{mod.rs,up.sql,down.sql}` directory AND registers the
     module (`pub mod m<ts>_<slug>;` in `migrations/mod.rs`, `&migrations::m<ts>_<slug>::M,`
     appended to `MIGRATIONS` in `registry.rs`).
   - Edit `up.sql` and `down.sql`. For migrations that need real Rust work (data backfills, calls
     into `MediaStore`, etc.), replace `mod.rs` with a hand-written `impl Migration` instead of
     `SqlMigration`.
   - Follow the migration rules in `AGENTS.md` (Migrations, under Architecture): extensions, and the
     PostgreSQL minimum.
   - Apply it: `cargo run -p aspen-migrate -- up`.
   - Regenerate `server/schema/src/schema.rs`:
     `cd server/schema && diesel print-schema > src/schema.rs`.
2. **Add the entity to `message_enum.rs`** — add a new variant to the `MessageEnumSource` enum with
   appropriate field annotations, and the entity-level options it needs (`no_events` for a record no
   client holds through the stream, `no_create`, `own_clients`). Its request bodies are then
   generated; one that cannot be goes into `api::hand_written` with its reason.
3. **Create `server/api/src/<entity>.rs`** — implement the HTTP handler functions following the REST
   API rules ([The REST API](../architecture/rest-api.md)): `POST /<entities>` or
   `POST /<parents>/{parent}/<entities>`, `GET`/`PATCH`/`DELETE /<entities>/{entity}`, plus any list
   endpoints, each with a complete `#[utoipa::path]`. Register the module in `server/api/src/lib.rs`
   and add a `TAG_*` constant.
4. **Create `server/app/src/<entity>.rs`** — implement the business logic functions. Register the
   module in `server/app/src/lib.rs`.
5. **Wire routes in `server/api/src/lib.rs`** — add `.routes(routes!(...))` calls in the `start`
   function.
6. **Add an ID type** (if needed) in `server/wire/src/lib.rs` using the `id_type!` macro, and
   re-export it from `server/app/src/lib.rs`.
7. **Decide who may use it** — check permissions in the app function
   (`app::permissions::require_member` or `channel_access`, then `require`), and document `403` on
   the handler when a permission can refuse. Answer the revocation checklist and the stays-in-step
   checklist (under Standards and expectations in `AGENTS.md`) for it, in its architecture file, and
   add its scenario to `scripts/check_permissions.py` ([Checks](checks.md#access-and-held-state)).
8. **Consider its rate limits** — the defaults cover every endpoint, but one that writes or is
   expensive usually wants its own entry in `server/app/src/rate_limits.toml`.
9. **Regenerate schemas** — run `pnpm codegen:regen` in `client/`, which writes the schemas afresh
   and generates the client's code from them, and fix whatever stops compiling there; the schema
   files are gitignored ([Building and running](building-and-running.md#4-the-schemas)).
