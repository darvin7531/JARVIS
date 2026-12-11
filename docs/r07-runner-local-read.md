# R07 runner-local read: disabled

`runner_read` is not registered, discoverable, or executable. The existing
adapter is not a security boundary: the service-owned socket directory permits
replacement, a public contract fingerprint does not authenticate a peer, and a
network namespace and UID checks do not prove confinement. Do not run its old
fixture on any host or with secrets.

Before enabling anything, restrict it to a disposable GitHub Actions fixture
with a trusted root provisioner, a root-owned socket directory and authenticated
server credentials (or an equivalent authenticated peer). Enforce, rather than
assume, closure of inherited external file descriptors, removal of privileges,
and bounded network and filesystem access for every process. Verify these
controls adversarially in isolated CI. A namespace comparison alone is not such
a verification. This would not prove cryptographic GitHub-hosted provenance;
runner and provisioner remain trust assumptions. No production or user-host use
is authorized. Service output remains untrusted.
