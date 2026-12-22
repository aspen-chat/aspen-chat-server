-- Jobs' keys compare by their bytes, whatever collation the database was made with, so the keys
-- of one subject are one range of the `(kind, key)` index (`app::profile_fanout::announcing`,
-- which reads `{user}/` up to `{user}0`). A language's collation skips punctuation such as `/`
-- when it compares, which puts other keys inside that range. Changing the column's type rebuilds
-- the index with it.
ALTER TABLE job ALTER COLUMN key TYPE TEXT COLLATE "C";
