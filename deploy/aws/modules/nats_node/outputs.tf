output "service" {
  description = "The server's service, which the configuration's tests read."
  value       = aws_ecs_service.this
}
