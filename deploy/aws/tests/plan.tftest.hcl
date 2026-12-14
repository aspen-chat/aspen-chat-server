# Plans the configuration against providers that answer with made-up values, so it needs no AWS
# account: `tofu test`. It checks what a mistake here would open or break without any error,
# not that AWS accepts the result.

# The provider checks the shape of an ARN wherever one is given, and the certificates' records
# are read by name, so those the mocks must answer in kind.
mock_provider "aws" {
  mock_resource "aws_vpc" {
    defaults = { ipv6_cidr_block = "2001:db8:42:ab00::/56" }
  }
  mock_resource "aws_iam_role" {
    defaults = { arn = "arn:aws:iam::123456789012:role/mock" }
  }
  mock_resource "aws_service_discovery_service" {
    defaults = { arn = "arn:aws:servicediscovery:eu-central-1:123456789012:service/srv-mock" }
  }
  mock_resource "aws_lb" {
    defaults = { arn = "arn:aws:elasticloadbalancing:eu-central-1:123456789012:loadbalancer/app/mock/0123456789abcdef" }
  }
  mock_resource "aws_lb_listener" {
    defaults = { arn = "arn:aws:elasticloadbalancing:eu-central-1:123456789012:listener/app/mock/0123456789abcdef/0123456789abcdef" }
  }
  mock_resource "aws_lb_target_group" {
    defaults = { arn = "arn:aws:elasticloadbalancing:eu-central-1:123456789012:targetgroup/mock/0123456789abcdef" }
  }
  mock_resource "aws_acm_certificate" {
    defaults = {
      arn = "arn:aws:acm:eu-central-1:123456789012:certificate/mock"
      domain_validation_options = [{
        domain_name           = "chat.example.org"
        resource_record_name  = "_mock.chat.example.org."
        resource_record_type  = "CNAME"
        resource_record_value = "_mock.acm-validations.aws."
      }]
    }
  }
}

mock_provider "aws" {
  alias = "us_east_1"

  mock_resource "aws_acm_certificate" {
    defaults = {
      arn = "arn:aws:acm:us-east-1:123456789012:certificate/mock"
      domain_validation_options = [{
        domain_name           = "media.chat.example.org"
        resource_record_name  = "_mock.media.chat.example.org."
        resource_record_type  = "CNAME"
        resource_record_value = "_mock.acm-validations.aws."
      }]
    }
  }
}

override_data {
  target = data.http.rds_ca
  values = {
    status_code   = 200
    response_body = "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----\n"
  }
}

variables {
  region          = "eu-central-1"
  domain          = "chat.example.org"
  route53_zone_id = "Z0000000000000"
  voice_servers = {
    voice-1 = { capacity = 120 }
    voice-2 = { capacity = 60, instance_type = "c7i.xlarge" }
  }
}

run "infrastructure_only" {
  command = plan

  assert {
    condition     = aws_ecs_service.api.desired_count == 0 && alltrue([for service in aws_ecs_service.voice : service.desired_count == 0])
    error_message = "Without an image tag no server may be started: there is no image to pull."
  }

  assert {
    condition     = length(terraform_data.release) == 0
    error_message = "Without an image tag there is no release to run."
  }
}

run "release" {
  command = plan

  variables {
    image_tag = "2026-10-12"
  }

  assert {
    condition     = aws_ecs_service.api.desired_count == 2 && length(terraform_data.release) == 1
    error_message = "A release runs the release task and the API servers."
  }

  assert {
    condition     = local.trusted_proxies == ["10.42.0.0/20", "10.42.16.0/20"]
    error_message = "Both servers must believe the load balancer's subnets, and nothing else, about client addresses."
  }

  # The private subnets must not overlap the ones the servers trust as proxies.
  assert {
    condition     = local.private_cidrs == ["10.42.128.0/20", "10.42.144.0/20"]
    error_message = "The private subnets moved."
  }

  assert {
    condition = toset([
      for rule in aws_vpc_security_group_ingress_rule.public : "${rule.ip_protocol}:${rule.from_port}-${rule.to_port}:${coalesce(rule.cidr_ipv4, rule.cidr_ipv6)}"
      ]) == toset(flatten([for cidr in ["0.0.0.0/0", "::/0"] : [
        "tcp:80-80:${cidr}",
        "tcp:443-443:${cidr}",
        "udp:40000-40999:${cidr}",
        "tcp:40000-40999:${cidr}",
        "udp:3478-3478:${cidr}",
    ]]))
    error_message = "Only the load balancer's ports and the voice servers' media and file transfer ports are open to the internet, over both families (docs/operators/installing/network-exposure.md)."
  }

  assert {
    condition     = aws_lb.this.ip_address_type == "dualstack" && toset(keys(aws_route53_record.deployment)) == toset(["A", "AAAA"])
    error_message = "The deployment answers over IPv6 too."
  }

  assert {
    condition = (
      aws_lb_listener.http.default_action[0].redirect[0].protocol == "HTTPS"
      && one(aws_lb_listener_rule.http_api.condition).path_pattern[0].values == toset(["/api/*"])
      && aws_lb_listener_rule.http_api.action[0].fixed_response[0].status_code == "403"
    )
    error_message = "Plain HTTP is sent on to HTTPS, but for the API's requests, which are refused, never redirected (docs/operators/installing/4-api-server.md)."
  }

  assert {
    condition = (
      local.voice_placement["voice-1"].ipv6 == "2001:db8:42:ab01:0:1:7666:a5f9"
      && local.voice_placement["voice-2"].ipv6 == "2001:db8:42:ab00:0:1:e858:41dc"
      && aws_instance.voice["voice-2"].ipv6_addresses == tolist(["2001:db8:42:ab00:0:1:e858:41dc"])
    )
    error_message = "Each voice server takes an IPv6 address in its subnet that follows from its name."
  }

  assert {
    condition = alltrue([
      for server in aws_ecs_task_definition.server : server.task_role_arn == aws_iam_role.server.arn
    ]) && jsondecode(aws_iam_role_policy.server_media.policy).Statement[0].Action == ["s3:GetObject", "s3:PutObject", "s3:DeleteObject", "s3:AbortMultipartUpload"]
    error_message = "The servers reach the bucket as their task role."
  }

  assert {
    condition     = startswith(jsondecode(aws_ecs_task_definition.server["api"].container_definitions)[0].image, "ghcr.io/aspen-chat/aspen-api:2026-10-12")
    error_message = "The servers run the published images by default."
  }

  assert {
    condition = (
      jsondecode(aws_ecs_task_definition.server["worker"].container_definitions)[0].healthCheck.command[0] == "CMD"
      && !can(jsondecode(aws_ecs_task_definition.server["api"].container_definitions)[0].healthCheck.command)
    )
    error_message = "A worker is replaced when its health endpoint stops answering."
  }

  assert {
    condition     = !aws_db_instance.this.publicly_accessible && aws_elasticache_replication_group.this.transit_encryption_enabled
    error_message = "The database is private, and Valkey is reached over TLS."
  }

  assert {
    condition = (
      aws_elasticache_replication_group.this.num_cache_clusters == 2
      && aws_elasticache_replication_group.this.automatic_failover_enabled
      && aws_elasticache_replication_group.this.multi_az_enabled
    )
    error_message = "Valkey keeps a replica in another zone, promoted when the primary fails."
  }

  assert {
    condition = (
      module.nats_1.service.deployment_minimum_healthy_percent == 0
      && module.nats_2.service.deployment_maximum_percent == 100
      && module.nats_3.service.wait_for_steady_state
    )
    error_message = "Each NATS server is replaced in place, and an apply waits for it before the next."
  }

  assert {
    # By the rules' roles: the mock provider gives every security group one id.
    condition = toset([
      for rule in local.internal_rules : rule[2] if rule[0] == "nats" && rule[1] == "nats"
    ]) == toset([6222, 8222])
    error_message = "The NATS servers reach each other's routes and monitoring ports, and nothing else of each other."
  }

  assert {
    condition     = module.media.public_prefixes == ["attachments", "attachment-previews", "icons", "link-preview-images"]
    error_message = "The read path serves the four prefixes clients read (docs/operators/installing/storage-read-path.md)."
  }

  assert {
    condition     = one(module.media.cors_origins) == "*"
    error_message = "Any origin may read what the read path serves (docs/operators/installing/storage-read-path.md)."
  }

  assert {
    condition = alltrue([
      for parameter in aws_elasticache_parameter_group.this.parameter : parameter.value == "noeviction"
      if parameter.name == "maxmemory-policy"
    ]) && length(aws_elasticache_parameter_group.this.parameter) == 1
    error_message = "Valkey must never evict."
  }

  assert {
    condition     = aws_instance.voice["voice-1"].instance_type == "c7i.large" && aws_instance.voice["voice-2"].instance_type == "c7i.xlarge"
    error_message = "A voice server takes its own instance type, or the architecture's default."
  }

  assert {
    condition = alltrue([
      for kind, keys in local.execution_secrets : kind == "server" ? keys == ["aspen-toml"] : !contains(keys, "aspen-toml")
      ]) && alltrue([
      for name in keys(var.voice_servers) : local.execution_secrets["voice-${name}"] == ["voice-${name}"]
    ])
    error_message = "Only the servers' execution role may read aspen.toml, and each voice server's reads its own file alone."
  }

  assert {
    condition     = alltrue([for voice in aws_instance.voice : strcontains(voice.user_data, "systemctl enable --now aspen-voice-imds.service")])
    error_message = "Every voice server's machine refuses the voice server the instance metadata service."
  }

}

run "beside_the_deployment_it_replaces" {
  command = plan

  variables {
    public_dns = false
  }

  assert {
    condition     = length(aws_route53_record.deployment) == 0
    error_message = "The name stays with the old deployment until the move."
  }

  assert {
    condition     = contains(local.restore_command, "--single-transaction") && contains(local.restore_command, "--exit-on-error")
    error_message = "A restore changes nothing unless all of it succeeds."
  }
}

run "arm" {
  command = plan

  variables {
    image_tag        = "2026-10-12"
    cpu_architecture = "ARM64"
  }

  assert {
    condition     = local.ecs_ami_parameter == "/aws/service/ecs/optimized-ami/amazon-linux-2023/arm64/recommended/image_id"
    error_message = "ARM voice servers boot the ARM image."
  }

  assert {
    condition     = aws_instance.voice["voice-1"].instance_type == "c7g.large"
    error_message = "ARM voice servers default to a Graviton instance."
  }
}

run "another_voice_server_moves_none" {
  command = plan

  variables {
    voice_servers = {
      voice-1 = { capacity = 120 }
      voice-2 = { capacity = 60 }
      a-first = { capacity = 60 }
    }
  }

  assert {
    condition     = local.voice_placement["voice-1"].ipv6 == "2001:db8:42:ab01:0:1:7666:a5f9" && local.voice_placement["voice-2"].subnet == 0
    error_message = "Adding a voice server must not move another to a new address or subnet, which would replace its machine."
  }
}

run "refuses_a_voice_server_named_media" {
  command = plan

  variables {
    voice_servers = { media = { capacity = 10 } }
  }

  expect_failures = [var.voice_servers]
}

# Applied against the made-up providers, which makes nothing but gives every value, so the
# configuration files can be read as they would be written. Without an image tag: a release
# would run a task.
run "configuration_files" {
  command = apply

  assert {
    condition = (
      strcontains(nonsensitive(local.aspen_toml), "trusted_proxies = [\"10.42.0.0/20\",\"10.42.16.0/20\"]")
      && strcontains(nonsensitive(local.aspen_toml), "sslmode=verify-full")
      && strcontains(nonsensitive(local.aspen_toml), "valkey_url = \"rediss://")
      && strcontains(nonsensitive(local.aspen_toml), "public_endpoint = \"https://s3.dualstack.eu-central-1.amazonaws.com\"")
      && !strcontains(nonsensitive(local.aspen_toml), "access_key")
    )
    error_message = "aspen.toml: ${nonsensitive(local.aspen_toml)}"
  }

  assert {
    condition = alltrue(flatten([
      for node, conf in local.nats_conf : [
        for name, id in random_uuid.voice :
        strcontains(nonsensitive(conf), "{ user: \"${name}\", password: ")
        && strcontains(nonsensitive(conf), "\"aspen.voice.command.${id.result}\"")
        && strcontains(nonsensitive(conf), "\"_INBOX_voice.${id.result}.>\"")
      ]
    ]))
    error_message = "nats.conf: ${nonsensitive(local.nats_conf["nats-1"])}"
  }

  assert {
    condition = alltrue([
      for node, conf in local.nats_conf :
      strcontains(nonsensitive(conf), "server_name: \"${node}\"")
      && strcontains(nonsensitive(conf), "@nats-1.aspen.internal:6222\",")
      && strcontains(nonsensitive(conf), "@nats-2.aspen.internal:6222\",")
      && strcontains(nonsensitive(conf), "@nats-3.aspen.internal:6222\"]")
    ])
    error_message = "Each NATS server is named for itself and routes to all three: ${nonsensitive(local.nats_conf["nats-2"])}"
  }

  assert {
    condition = (
      strcontains(nonsensitive(local.aspen_toml), "nats_url = [\"nats://nats-1.aspen.internal:4222\",\"nats://nats-2.aspen.internal:4222\",\"nats://nats-3.aspen.internal:4222\"]")
      && strcontains(nonsensitive(local.aspen_toml), "replicas = 3")
      && alltrue([for name, toml in local.voice_server_toml : strcontains(nonsensitive(toml), "nats-3.aspen.internal:4222")])
    )
    error_message = "Both servers are given every NATS server, and the API servers keep each stream on all three."
  }

  assert {
    condition = alltrue([
      for name, id in random_uuid.voice :
      strcontains(nonsensitive(local.voice_server_toml[name]), "id = \"${id.result}\"")
      && strcontains(nonsensitive(local.voice_server_toml[name]), "user = \"${name}\"")
      && strcontains(nonsensitive(local.voice_server_toml[name]), "min_port = 40000")
      && strcontains(nonsensitive(local.voice_server_toml[name]), "\"${local.voice_placement[name].ipv6}\"]")
    ])
    error_message = "voice_server.toml: ${nonsensitive(local.voice_server_toml["voice-1"])}"
  }
}
