# The state holds the Valkey passwords, so it is encrypted and a run that cannot encrypt it fails. The key provider
# `state` is not written here: its passphrase comes only from the environment (TF_ENCRYPTION), which OpenTofu merges
# with this block, so the passphrase is never in the repository.
terraform {
  encryption {
    method "aes_gcm" "state" {
      keys = key_provider.pbkdf2.state
    }

    state {
      method   = method.aes_gcm.state
      enforced = true
    }

    plan {
      method   = method.aes_gcm.state
      enforced = true
    }
  }
}
