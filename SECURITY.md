# Security

rdper treats RDP servers, certificate chains, authentication-service replies, and saved profiles as untrusted input. Protecting credentials and the local computer takes priority over connecting to legacy servers.

## Enforced controls

- TLS 1.2 or 1.3 with Rustls and AWS-LC. Post-quantum key exchange is preferred when supported by the peer; it is not required for compatibility.
- New contacts require NLA. TLS-only and TLS fallback require an explicit profile setting. Unencrypted standard RDP is disabled. Existing saved security choices are respected.
- OS certificate roots and hostname checks apply to new servers. An invalid certificate requires explicit fingerprint approval. A remembered SHA-256 leaf fingerprint is scoped to host and port and cannot be replaced silently, including by a certificate with a valid CA chain. Handshake signature verification always checks possession of the private key. TLS session resumption is disabled so each connection checks identity again.
- TLS session-key logging is disabled, including when `SSLKEYLOGFILE` is set. Authentication proxies require HTTPS, reject redirects and URL credentials, and do not inherit environment proxy settings.
- Passwords use the OS credential vault. Contact files contain no passwords and there is no plaintext fallback. Vault failures are visible. Encryption and unlock policy remain the responsibility of the configured OS vault; an unprotected vault cannot provide at-rest protection.
- Credentials are bound to the contact UUID, canonical host/port, username, and domain. Editing an authentication target clears the field and never reuses the previous target's secret automatically. Selecting a contact does not retrieve its password; saved secrets are loaded only for an explicit Connect/reconnect action. Password fields clear after successful vault saving, connection, profile changes, loss of application focus, or 60 seconds without a password edit. Connect can retrieve the saved password again. Blank-password sign-in is rejected.
- Application-owned password buffers are zeroized on drop and password-field undo history is disabled. The GUI toolkit and protocol libraries may retain additional copies needed for authentication and session reactivation; complete memory erasure is not claimed. Unix core dumps are disabled before UI startup. Linux also disables ordinary same-user process dumping through `PR_SET_DUMPABLE`. This does not protect against an administrator, a compromised OS, or code already running inside the application. Equivalent Windows dump hardening has not been implemented.
- Server desktop allocation is capped at 16,777,216 pixels. Static-channel carrier messages are limited to 1 MiB; display-control messages to 16 KiB. Retained server cursors are capped at 64 shapes and 16 MiB; each accepted bitmap is at most 512 × 512 pixels. Authentication requests/replies are limited to 1 MiB and an eight-second deadline, and UDP accepts responses only from the selected KDC. Session event, input, and credential-request queues are bounded. Profile reads are limited to 4 MiB and writes replace files atomically.
- Plain-text clipboard sharing requires per-contact opt-in and keyboard capture. Local data is offered only on explicit paste; there is no ambient clipboard polling. Remote text is accepted only after a Unicode-text request and capped at 256 KiB, with strict UTF-16 validation. File/image/HTML transfer capabilities are not offered. Drive sharing, audio, and arbitrary external RDP executables are not enabled.
- Automatic reconnect is limited to transport failures after a successful session, with three retries and 1/2/4-second delays. Identity/authentication/protocol failures and explicit server termination are not retried. A verified session certificate remains pinned in memory across retries. No pending input or clipboard paste is replayed. The worker retains credentials only for the active session/retry lifetime.
- Remmina import accepts bounded regular files and metadata only, caps each file at 64 KiB and each batch at 1000 contacts, skips duplicates, rejects SSH-tunnel profiles, and never imports credentials or certificate exceptions. Unencrypted security settings become NLA; explicit TLS profiles remain TLS.

These bounds cover the application's configured interfaces. They do not prove that every dependency parser has bounded resource use.

## Dependency and build policy

Cargo and Nix dependencies are locked. CI actions are pinned to commit hashes, checkout credentials are not retained, and workflow permissions are read-only. CI builds/tests Linux, Windows, and macOS when hosted on GitHub. A separate workflow checks RustSec advisories, dependency sources, and wildcard constraints on changes and weekly. Dependabot proposes dependency and action updates; updates require review.

`cargo deny --locked check advisories bans sources` blocks listed vulnerabilities, unsoundness notices, yanked releases, and unknown registries/git sources. Five maintenance-only advisory exceptions are listed individually in `deny.toml`, with dependency paths and removal conditions. They cover SSPI's DNS helper, egui's font parser, and the current Secret Service backend. They are maintenance debt and do not waive vulnerability advisories for those packages. A local iso7816 compatibility patch requires heapless >=0.9.4 to remove the transitive collection unsoundness advisories; the dependency policy forbids older heapless versions. Patch provenance and removal conditions are in vendor/iso7816/RDPER-PATCH.md. Reassess them when upgrading dependencies.

## Validation and remaining work

Security regressions cover CA-valid certificate replacement, unknown issuers, hostname mismatch, real-handshake key-log suppression, NLA downgrade rejection, oversized TCP/HTTPS replies including chunked bodies, authentication redirects, unexpected UDP senders, display reassembly limits, password expiration/stale replies, profile bounds, and process dump controls. Existing integration tests cover TLS/NLA, certificate rejection, pixel rendering, input, cancellation, and repeated live resizing.

Local execution uses isolated loopback-only namespaces, read-only source/toolchains, scratch-only writable storage, an allowlisted empty environment, and CPU/memory/process/disk/time limits. GUI and real-vault checks use a private Xvfb display and a private D-Bus/keyring with disposable credentials. Production contacts, passwords, servers, and the user's desktop are not used for these checks.

This is targeted hardening, not an independent audit or proof of parity with another client. Disposable Windows RDP and private xrdp interoperability probes are wired into CI. Broad Windows/macOS interoperability, real-domain Kerberos testing, sustained protocol fuzzing, signed/notarized distribution, and independent security review remain necessary. Review this policy and the dependency scan before distributing a release.

## Reporting

Report security issues privately to the repository maintainer. Include the affected revision, a minimal reproduction using disposable accounts, and expected versus observed behavior. Do not include production credentials, private keys, or private connection files in public issues.
