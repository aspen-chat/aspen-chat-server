-- Every foreign key's referencing column leads an index, so deleting (or `SET NULL`ing) the row
-- it references finds the rows that name it without reading the whole table. A column that is
-- null on most rows gets a partial index of the rows that name something, which the foreign key's
-- own check (`WHERE column = $1`) implies. A partial index of some other predicate
-- (`deleted_at IS NULL`) is no use to that check, so a column with only such an index gets a full
-- one too. `aspen_migrate`'s `every_foreign_key_leads_an_index` refuses a foreign key added
-- without one.

CREATE INDEX user_banned_by ON "user" (banned_by) WHERE banned_by IS NOT NULL;
CREATE INDEX community_owner ON community (owner);
CREATE INDEX icon_uploaded_by ON icon (uploaded_by);
CREATE INDEX attachment_uploader ON attachment (uploader);
CREATE INDEX invite_created_by ON invite (created_by);
CREATE INDEX poll_created_by ON poll (created_by);
CREATE INDEX poll_option_written_by ON poll_option (written_by) WHERE written_by IS NOT NULL;
CREATE INDEX voice_session_started_by ON voice_session (started_by);
CREATE INDEX voice_server_failure_user ON voice_server_failure ("user");
CREATE INDEX benchmark_user_user ON benchmark_user ("user");
CREATE INDEX benchmark_community_community ON benchmark_community (community);
CREATE INDEX registration_invite_created_by ON registration_invite (created_by);
CREATE INDEX community_role_bot ON community_role (bot) WHERE bot IS NOT NULL;
CREATE INDEX moderation_log_actor ON moderation_log (actor);
CREATE INDEX moderation_log_community ON moderation_log (community);
CREATE INDEX federated_deployment_added_by ON federated_deployment (added_by);
CREATE INDEX federation_list_entry_added_by ON federation_list_entry (added_by);
CREATE INDEX push_subscription_push_key ON push_subscription (push_key);
CREATE INDEX voice_ring_caller ON voice_ring (caller);
CREATE INDEX custom_emoji_created_by ON custom_emoji (created_by);
CREATE INDEX community_ban_banned_by ON community_ban (banned_by);
CREATE INDEX community_ban_user ON community_ban ("user");
CREATE INDEX deployment_settings_icon ON deployment_settings (icon) WHERE icon IS NOT NULL;
CREATE INDEX report_case_closed_by ON report_case (closed_by);
CREATE INDEX report_case_community ON report_case (community) WHERE community IS NOT NULL;
CREATE INDEX report_by_category ON report (category);
CREATE INDEX community_plugin_updated_by ON community_plugin (updated_by);
CREATE INDEX plugin_notice_plugin ON plugin_notice (plugin);
CREATE INDEX plugin_notice_user ON plugin_notice ("user");
CREATE INDEX newsletter_post_author ON newsletter_post (author);
CREATE INDEX newsletter_post_sent_by ON newsletter_post (sent_by);
CREATE INDEX message_author ON message (author);
CREATE INDEX notification_setting_user ON notification_setting ("user");
CREATE INDEX custom_emoji_community ON custom_emoji (community);
CREATE INDEX report_case_subject ON report_case (subject);
