# Planned with no value for any variable: the variables that must be supplied are the ones this reports, and
# scripts/check.sh compares them with the list it holds. Run with -test-directory=tests_missing; it must fail.

mock_provider "aws" {}
mock_provider "random" {}

run "nothing_given" {
  command = plan
}
