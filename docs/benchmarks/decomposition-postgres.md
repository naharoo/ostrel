# Decomposition on Postgres

The `decomposition` benchmark runs on Postgres: `just bench --backend postgres --only decomposition`. The server reads `track_functions = all`, so the window tells each function of the Backend per call beside the node's CPU and the server container's CPU.

One smoke run, 300 calls, 1 in flight, one run, on a Mac with the server in a local Docker container (not the benchmark rig; the numbers show the shape, not the capacity):

```
decomposition on postgres, 1 in flight:
300 calls in 6.135 s with 1 in flight: 48.9 calls/s, 20.451 ms in the system per call on average (calls in flight over the rate)
node cpu: 1.067 ms user + 0.333 ms system per call; 0.07 CPUs of its 2 busy over the 6.135 s window (3%)
postgres cpu: 9.729 ms per call; 0.48 CPUs busy over the window
postgres commits per call: 14.75; every transition calls pg_notify, and a commit that notifies takes the notify-queue lock, whether or not a node listens (ADR 1322)
postgres statements per call: 47.59 (pg_stat_statements)
postgres function claim_invocations: 1.74 per call, 714.0 us of its own time per call, 914.1 us with what it calls
postgres function dispatch_and_claim: 0.96 per call, 261.5 us of its own time per call, 513.5 us with what it calls
postgres function complete_attempt: 1.00 per call, 226.3 us of its own time per call, 729.5 us with what it calls
postgres function admit: 1.01 per call, 210.0 us of its own time per call, 263.8 us with what it calls
postgres function claim_scan: 6.14 per call, 183.3 us of its own time per call, 189.3 us with what it calls
postgres function start_attempt: 1.00 per call, 117.6 us of its own time per call, 131.1 us with what it calls
postgres function leave_for_dispatch: 1.01 per call, 87.4 us of its own time per call, 87.4 us with what it calls
postgres function finish_call: 1.00 per call, 84.8 us of its own time per call, 94.1 us with what it calls
postgres function attempt_moves: 1.00 per call, 70.0 us of its own time per call, 78.4 us with what it calls
postgres function claim_expired: 0.21 per call, 63.4 us of its own time per call, 63.4 us with what it calls
```

Every transition calls `pg_notify`; the commits-per-call line is the count that takes the notify-queue lock (ADR 1322).
