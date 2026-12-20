"""The fixtures of the Python SDK in the cross-language matrix of Ostrel.

Two programs, one contract and one line protocol in one direction, as ADR 1041
scripts them: `responder` serves the five ops of `acme.orders.v1` and prints
`ready`, `caller` performs one exchange and prints its transcript. Nothing here
knows which language is on the other side of a cell.
"""
