# 0981. The Python runtime signs private-key assertions with `cryptography` and depends on nothing else for them

- Status: Accepted
- Date: 2026-12-19

## Context

A client that authenticates with a private key signs one assertion per token request (RFC 7523): a JWT valid for a minute, with a `jti` of its own, signed EdDSA, ES256 or RS256 by the JWK it holds. The Python standard library signs none of them. The runtime already depends on `h2` and `protobuf`, which are pure Python; a signature scheme written by hand would be the one piece of the SDK that handles key material and that nobody should maintain.

## Decision

`cryptography` is a runtime dependency of the package, not an extra: a client configured with a private key cannot start without it, and a package that installs without the thing its first rpc needs is a package that fails late. Nothing else is added for assertions; the JWT is encoded by the runtime itself (three base64url segments), and a JWK that is no private key the runtime can sign with is refused by name, never quoting the key.

The licence policy of the package admits two expressions it did not before, because the licence check compares a package's whole expression as it reports it: `MIT-0` (`cffi`, a dependency of `cryptography`) and `Apache-2.0 OR BSD-3-Clause` (`cryptography`). Both are permissive under every arm. The two are listed for the maintainer's approval in the pull request's dependency list.

## Consequences

An install of the SDK pulls `cryptography` and, on a platform with no wheel, a compiler. The wheels exist for every platform the SDK supports, so the cost is the size of the install. A client that authenticates with a client secret never touches the dependency at run time.
