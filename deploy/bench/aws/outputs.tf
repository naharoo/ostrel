# Names and counts the scripts and the runbook read. Nothing here is a secret.

output "node_task_count" {
  description = "The tasks `just bench-aws-up` sets the service to, after the migrate."
  value       = local.node_count
}

output "reset_command" {
  description = "The command the remote rig is given to reset with, on the bench host."
  value       = "/usr/local/bin/bench-cluster reset"
}

output "node_config" {
  description = "The config every node reads, for the check and the runbook; it holds no secret."
  value       = local.node_config
}

output "bench_host_environment" {
  description = "The environment of the scripts, which the bench host holds in /etc/ostrel-bench/bench.env and the maintainer's recipes read from here."
  value       = local.bench_host_environment
}

output "bench_host_instance_id" {
  value = aws_instance.bench_host.id
}

output "region" {
  value = var.region
}

output "log_group" {
  value = aws_cloudwatch_log_group.bench.name
}

output "agent_role_name" {
  value = aws_iam_role.agent.name
}
