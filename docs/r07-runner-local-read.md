# R07 runner-local read candidate

`runner_read` is explicitly disabled until the remaining sandbox protections are independently verified. The authentication fixture is for disposable GitHub-hosted Actions runners only, not a production deployment.

A trusted root provisioner creates the root-owned, non-writable socket directory, binds the root-owned socket, and drops to dedicated UID 22001 before listening. The broker checks the ownership and modes of the socket and its parent path, and checks the service UID using Linux `SO_PEERCRED`. The service UID cannot replace the socket. The fixed request constant identifies the approved operation; it is not a cryptographic fingerprint or proof of service code identity.

This boundary assumes trusted root, exclusive dedicated UIDs, and no untrusted process under the service UID: any process with that UID can impersonate the service by inheriting or receiving the listening socket. It is not remote attestation. Do not enable on persistent hosts or where these assumptions do not hold.

The agent can verify a single, non-resumed runner observation against `/run/jarvis-r07-evidence/fixture.json`, separately provisioned by trusted CI root, with root-owned non-writable parent directories and a root-owned read-only regular file. The file binds the exact tool, action, resource, public classification, endpoint, operation ID and value; the durable checkpoint records its SHA-256. Missing or untrusted evidence fails closed. Trusted root must not alter evidence during the run, and the agent must lack root or capabilities allowing it to alter these paths. Dispatch is still disabled; this verifier does not establish sandbox readiness.
