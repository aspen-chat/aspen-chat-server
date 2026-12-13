-- Federation keys are ML-DSA-65 and Ed25519 together (`aspen_federation_core::composite`):
-- the public key is 1952 bytes of ML-DSA-65 then 32 of Ed25519, and the private key the two
-- 32-byte seeds. An Ed25519 key alone is no longer used, so this deployment's keys are dropped
-- and the server makes a composite one as it starts, with no handover from them, and the keys
-- pinned for other deployments are forgotten: each is pinned afresh, as on first contact, the
-- next time it is contacted, and a key one offered is no longer waiting to be accepted.
DELETE FROM federation_key;
ALTER TABLE federation_key
    DROP CONSTRAINT federation_key_public_key_check,
    ADD CONSTRAINT federation_key_public_key_check CHECK (octet_length(public_key) = 1984),
    ADD CONSTRAINT federation_key_private_key_check CHECK (octet_length(private_key) = 64);

UPDATE federated_deployment
SET public_key = NULL, first_contact_at = NULL, offered_key = NULL, offered_key_at = NULL
WHERE public_key IS NOT NULL OR offered_key IS NOT NULL;
ALTER TABLE federated_deployment
    DROP CONSTRAINT federated_deployment_public_key_check,
    ADD CONSTRAINT federated_deployment_public_key_check CHECK (octet_length(public_key) = 1984),
    DROP CONSTRAINT federated_deployment_offered_key_check,
    ADD CONSTRAINT federated_deployment_offered_key_check CHECK (octet_length(offered_key) = 1984);
