-- View all channels (bit 17), the community permission to view every channel and category
-- whatever their overrides say (`app::permissions::CommunityAccess::in_channel`), goes to every
-- role that holds every permission named before it, as the Admin template does. The everyone
-- role is left out even then: giving it to everyone would show every private channel to every
-- member.
UPDATE community_role SET permissions = permissions | (1::BIGINT << 17)
    WHERE NOT everyone AND permissions & 281470681874431 = 281470681874431;
