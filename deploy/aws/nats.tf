# NATS, a JetStream cluster of three servers, each a service of its own (modules/nats_node).
# Every stream keeps a replica on each server (`[nats] replicas`), in memory: a server replaced
# starts empty and copies them from the other two, so the streams outlive any one server. The
# three are updated one at a time, each once the one before it is current with the cluster, so
# two always hold every stream.
resource "aws_service_discovery_private_dns_namespace" "this" {
  name = "${var.name}.internal"
  vpc  = aws_vpc.this.id
}

resource "random_password" "nats_route" {
  length  = 40
  special = false
}

locals {
  nats_nodes = ["nats-1", "nats-2", "nats-3"]
  nats_host  = { for node in local.nats_nodes : node => "${node}.${aws_service_discovery_private_dns_namespace.this.name}" }
  nats_peers = { for node in local.nats_nodes : node => [for other, host in local.nats_host : host if other != node] }

  nats_shared = {
    name               = var.name
    namespace_id       = aws_service_discovery_private_dns_namespace.this.id
    namespace          = aws_service_discovery_private_dns_namespace.this.name
    cluster_id         = module.cluster.id
    cpu                = var.nats.cpu
    memory             = var.nats.memory
    runtime_platform   = local.runtime_platform
    execution_role_arn = module.cluster.execution_role_arns["nats"]
    log_configuration  = module.cluster.log_configuration["nats"]
    subnets            = aws_subnet.public[*].id
    security_group     = local.sg["nats"]
  }
}

module "nats_1" {
  source        = "./modules/nats_node"
  node          = "nats-1"
  peers         = local.nats_peers["nats-1"]
  config_secret = local.config_secret["nats-conf-nats-1"]
  shared        = local.nats_shared
}

module "nats_2" {
  source        = "./modules/nats_node"
  node          = "nats-2"
  peers         = local.nats_peers["nats-2"]
  config_secret = local.config_secret["nats-conf-nats-2"]
  shared        = local.nats_shared
  depends_on    = [module.nats_1]
}

module "nats_3" {
  source        = "./modules/nats_node"
  node          = "nats-3"
  peers         = local.nats_peers["nats-3"]
  config_secret = local.config_secret["nats-conf-nats-3"]
  shared        = local.nats_shared
  depends_on    = [module.nats_2]
}
