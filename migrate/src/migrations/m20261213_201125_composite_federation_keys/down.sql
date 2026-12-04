DELETE FROM federation_key;
ALTER TABLE federation_key
    DROP CONSTRAINT federation_key_private_key_check,
    DROP CONSTRAINT federation_key_public_key_check,
    ADD CONSTRAINT federation_key_public_key_check CHECK (octet_length(public_key) = 32);

UPDATE federated_deployment
SET public_key = NULL, first_contact_at = NULL, offered_key = NULL, offered_key_at = NULL
WHERE public_key IS NOT NULL OR offered_key IS NOT NULL;
ALTER TABLE federated_deployment
    DROP CONSTRAINT federated_deployment_public_key_check,
    ADD CONSTRAINT federated_deployment_public_key_check CHECK (octet_length(public_key) = 32),
    DROP CONSTRAINT federated_deployment_offered_key_check,
    ADD CONSTRAINT federated_deployment_offered_key_check CHECK (octet_length(offered_key) = 32);
