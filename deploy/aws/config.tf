# The three configuration files, written as the operator guide describes them and handed to
# each container as a secret it writes into its working directory before starting.

resource "random_password" "nats_server" {
  length  = 40
  special = false
}

resource "random_password" "nats_voice" {
  for_each = var.voice_servers
  length   = 40
  special  = false
}

# The id each voice server is registered under and reports as, which its NATS user's
# permissions name too. A server removed from `voice_servers` and added again gets another.
resource "random_uuid" "voice" {
  for_each = var.voice_servers
}

locals {
  public_url = "https://${var.domain}"
  # Every server of the cluster, so a client reaches it while any one is replaced. The streams'
  # sizes are read from one server's limit, which every server shares.
  nats_url         = [for node in local.nats_nodes : "nats://${local.nats_host[node]}:4222"]
  nats_monitor_url = "http://${local.nats_host["nats-1"]}:8222"

  # The load balancer's nodes take addresses in the public subnets, and are the only proxies
  # the security groups let reach either server.
  trusted_proxies = local.public_cidrs

  # The templates take every value as it is written in the file (../templates/README.md).
  email_toml = var.email == null ? "" : "\n[email]\nsmtp_url = ${jsonencode(var.email.smtp_url)}\nfrom = ${jsonencode(var.email.from)}\n"

  aspen_toml = templatefile("${path.module}/../templates/aspen.toml.tftpl", merge(
    { for key, value in {
      public_url       = local.public_url
      database_url     = local.database_url
      valkey_url       = local.valkey_url
      nats_url         = local.nats_url
      nats_password    = random_password.nats_server.result
      nats_monitor_url = local.nats_monitor_url
      nats_replicas    = length(local.nats_nodes)
      trusted_proxies  = local.trusted_proxies
      s3_endpoint      = "https://s3.${var.region}.amazonaws.com"
      media_url        = module.media.public_base_url
      bucket           = module.media.bucket
      region           = var.region
    } : key => jsonencode(value) },
    # Clients upload to the bucket over IPv6 too: the dual-stack name, path-style as the server
    # signs.
    { s3_more = "public_endpoint = ${jsonencode("https://s3.dualstack.${var.region}.amazonaws.com")}\n", more = local.email_toml },
  ))

  voice_server_toml = {
    for name, voice in var.voice_servers : name => templatefile("${path.module}/../templates/voice_server.toml.tftpl", merge({
      for key, value in {
        id                = random_uuid.voice[name].result
        name              = name
        nats_url          = local.nats_url
        listen_addr       = "0.0.0.0:9000"
        nats_password     = random_password.nats_voice[name].result
        trusted_proxies   = local.trusted_proxies
        announced_address = [aws_eip.voice[name].public_ip, local.voice_placement[name].ipv6]
        min_port          = var.voice_media_ports.min
        max_port          = var.voice_media_ports.max
      } : key => jsonencode(value)
    }, { rtc_more = "", more = "" }))
  }

  nats_conf = { for node in local.nats_nodes : node => templatefile("${path.module}/../templates/nats.conf.tftpl", {
    server_name    = jsonencode(node)
    tls            = ""
    listen         = jsonencode("0.0.0.0:4222")
    monitor        = jsonencode("0.0.0.0:8222")
    cluster_name   = jsonencode(var.name)
    cluster_listen = jsonencode("0.0.0.0:6222")
    # Every server, this one too, which NATS recognises as itself.
    routes         = jsonencode([for host in values(local.nats_host) : "nats-route://route:${random_password.nats_route.result}@${host}:6222"])
    route_password = jsonencode(random_password.nats_route.result)
    # NATS reads the machine's memory, not its container's, so it is told what it may reserve.
    max_memory_store_bytes = floor(var.nats.memory * 5 / 8) * 1024 * 1024
    server_password        = jsonencode(random_password.nats_server.result)
    voice_users = join("", [
      for name, _ in var.voice_servers : templatefile("${path.module}/../templates/nats_voice_user.tftpl", {
        user     = jsonencode(name)
        password = jsonencode(random_password.nats_voice[name].result)
        id       = random_uuid.voice[name].result
      })
    ])
  }) }

  configs = merge(
    { aspen-toml = local.aspen_toml, database-password = random_password.database.result },
    { for node, conf in local.nats_conf : "nats-conf-${node}" => conf },
    { for name, toml in local.voice_server_toml : "voice-${name}" => toml },
  )
}

resource "aws_secretsmanager_secret" "config" {
  for_each = toset(concat(
    ["aspen-toml", "database-password"],
    [for node in local.nats_nodes : "nats-conf-${node}"],
    [for name in keys(var.voice_servers) : "voice-${name}"],
  ))
  name_prefix = "${var.name}/${each.key}-"
}

resource "aws_secretsmanager_secret_version" "config" {
  for_each      = aws_secretsmanager_secret.config
  secret_id     = each.value.id
  secret_string = local.configs[each.key]
}

locals {
  # Each names one version of its file, so a changed file is a changed task definition, which
  # its service rolls out, and a task started later reads the file it was deployed with.
  config_secret = {
    for key, version in aws_secretsmanager_secret_version.config :
    key => "${version.secret_arn}:::${version.version_id}"
  }
}
