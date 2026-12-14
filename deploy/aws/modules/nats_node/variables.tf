variable "node" {
  description = "The server's name: its NATS `server_name`, its service's, and its name in the private DNS namespace."
  type        = string
}

variable "peers" {
  description = "The other servers' names in the private DNS namespace, whose monitoring ports the health check asks."
  type        = list(string)
}

variable "config_secret" {
  description = "The ARN of the secret holding this server's nats.conf."
  type        = string
}

variable "shared" {
  description = "What every server of the cluster is started with alike."
  type = object({
    name               = string
    namespace_id       = string
    namespace          = string
    cluster_id         = string
    cpu                = number
    memory             = number
    runtime_platform   = object({ operating_system_family = string, cpu_architecture = string })
    execution_role_arn = string
    log_configuration  = any
    subnets            = list(string)
    security_group     = string
  })
}
