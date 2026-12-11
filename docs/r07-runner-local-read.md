# R07 runner-local read candidate

`runner_read` is restricted to the disposable GitHub-hosted Actions fixture in
`real-read-isolation.yml`. It reads only `fixture/item` from the Unix socket
`/run/jarvis-r07-read/service.sock`, authenticating the service's dedicated
UID 22001 with `SO_PEERCRED`. The proposal contains the fixed socket identity
and the SHA-256 fingerprint of
`jarvis-r07-runner-local-read-v1|unix:/run/jarvis-r07-read/service.sock|uid:22001|read:fixture/item`.
The broker requires a public-data contract and durable one-use approval, checks
the namespace and dedicated client UID before dispatch, and bounds the response.
There is no arbitrary endpoint, credentials, or write operation.

This is not remote attestation of GitHub or proof of service code identity: the
security boundary assumes a trusted root provisioner on a fresh disposable
runner, exclusive dedicated UIDs, a clean process environment and no secrets.
Do not enable it on a persistent host or with untrusted processes holding those
UIDs. A missing namespace, identity or transport fails closed. Service output is
untrusted and independent verification is not implemented.
