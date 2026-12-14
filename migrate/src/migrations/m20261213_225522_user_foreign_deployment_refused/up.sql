-- When this deployment told the other one that the user is refused there (a ban, or its
-- emigration gate closing to it), cleared when they sign in there again. A gate closing tells
-- only the users not told already, walking them by the index.
ALTER TABLE user_foreign_deployment ADD COLUMN refused_at TIMESTAMPTZ;

CREATE INDEX user_foreign_deployment_untold ON user_foreign_deployment (domain, "user")
    WHERE refused_at IS NULL;
