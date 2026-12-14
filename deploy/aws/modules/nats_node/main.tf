# One server of the NATS cluster: a service of one task, found by a name of its own, which the
# other servers' routes and the API and voice servers' `nats_url` name.

resource "aws_service_discovery_service" "this" {
  name = var.node

  dns_config {
    namespace_id   = var.shared.namespace_id
    routing_policy = "MULTIVALUE"

    dns_records {
      type = "A"
      ttl  = 10
    }
  }
}

resource "aws_ecs_task_definition" "this" {
  family                   = "${var.shared.name}-${var.node}"
  requires_compatibilities = ["FARGATE"]
  network_mode             = "awsvpc"
  cpu                      = var.shared.cpu
  memory                   = var.shared.memory
  execution_role_arn       = var.shared.execution_role_arn

  runtime_platform {
    operating_system_family = var.shared.runtime_platform.operating_system_family
    cpu_architecture        = var.shared.runtime_platform.cpu_architecture
  }

  container_definitions = jsonencode([{
    name       = "nats"
    image      = "public.ecr.aws/docker/library/nats:2.11-alpine"
    essential  = true
    entryPoint = ["sh", "-ec"]
    command = [<<-EOT
      umask 077
      printf '%s' "$NATS_CONF" > /tmp/nats.conf
      unset NATS_CONF
      exec nats-server --config /tmp/nats.conf
    EOT
    ]
    secrets = [{ name = "NATS_CONF", valueFrom = var.config_secret }]
    portMappings = [
      { containerPort = 4222, protocol = "tcp" },
      { containerPort = 6222, protocol = "tcp" },
      { containerPort = 8222, protocol = "tcp" },
    ]
    # Healthy once the server is current with its cluster and every stream it keeps, which a
    # rolling update waits for before it replaces the next server. A server no peer answers is
    # alone, as the first one started is, and the survivor of two lost; it cannot be current
    # with a cluster that is not there, and replacing it would lose what it keeps, so it counts
    # as healthy. The image's own BusyBox fetches each answer.
    healthCheck = {
      command = ["CMD-SHELL", join("\n", concat(
        ["wget -q -T 2 -O /dev/null http://127.0.0.1:8222/healthz && exit 0"],
        [for peer in var.peers : "wget -q -T 2 -O /dev/null 'http://${peer}:8222/healthz?js-enabled-only=true' && exit 1"],
        ["exit 0"],
      ))]
      interval    = 15
      timeout     = 10
      retries     = 3
      startPeriod = 30
    }
    logConfiguration = var.shared.log_configuration
  }])
}

resource "aws_ecs_service" "this" {
  name            = var.node
  cluster         = var.shared.cluster_id
  task_definition = aws_ecs_task_definition.this.arn
  launch_type     = "FARGATE"
  desired_count   = 1

  # The old task stops before the new one starts: two servers of one name would both claim the
  # cluster's place for it. Its replacement starts empty and catches up from the other two.
  deployment_minimum_healthy_percent = 0
  deployment_maximum_percent         = 100

  # An apply goes on to the next server only once this one is current with the cluster, so
  # the other two always keep every stream.
  wait_for_steady_state = true

  network_configuration {
    subnets          = var.shared.subnets
    security_groups  = [var.shared.security_group]
    assign_public_ip = true
  }

  service_registries {
    registry_arn = aws_service_discovery_service.this.arn
  }
}
