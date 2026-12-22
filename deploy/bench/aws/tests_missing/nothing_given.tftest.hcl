# Planned with no value for any variable: the variables that must be supplied are the ones this reports, and
# scripts/bench-aws-check.sh compares them with the list it holds. Run with -test-directory=tests_missing; it must fail.

mock_provider "aws" {
  mock_resource "aws_iam_role" {
    defaults = {
      arn = "arn:aws:iam::123456789012:role/mock"
    }
  }
  mock_resource "aws_service_discovery_service" {
    defaults = {
      arn = "arn:aws:servicediscovery:us-east-1:123456789012:service/mock"
    }
  }
  mock_data "aws_iam_policy" {
    defaults = {
      arn = "arn:aws:iam::aws:policy/mock"
    }
  }
}
mock_provider "random" {}

run "nothing_given" {
  command = plan
}
