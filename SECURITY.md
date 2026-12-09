# Security Policy

## Reporting a vulnerability

Please do **not** open a public issue for security problems.

Report vulnerabilities privately through
[GitHub Security Advisories](https://github.com/bastianhenneberg/ai-brain-harness/security/advisories/new)
on `bastianhenneberg/ai-brain-harness`. Include the affected version, the
platform, steps to reproduce and, if possible, the impact you expect. You will
get an acknowledgement as soon as the report has been read, and we will
coordinate a fix and a disclosure date with you.

## Supported versions

Only the **latest release** receives security fixes. Please update before
reporting, and check whether the problem still occurs there.

## Threat model

The harness is a companion CLI and tray for a self-hosted AI Brain instance.
What it holds and what it may do:

- **Credentials.** The harness holds an OAuth token for exactly one AI Brain
  instance. It is stored in a config file that is created with mode `0600`
  from the start (inside a `0700` directory) — never written world-readable
  and tightened afterwards. Debug output redacts the client secret.
- **Network.** It talks only to the configured instance origin. Discovery
  enforces `https` and requires every advertised endpoint to share that
  origin; plain `http` is accepted only for `localhost`. All HTTP requests
  have timeouts.
- **Local control.** The MCP tools it exposes can act on the local machine
  (processes, files, screen, input) only within the mask and permission level
  ("Hoheit") that the server grants for this device. The mask refuses tools
  that change state unless that permission is present. Process checks verify
  the actual binary, not just a command line.
- **Privileges.** The tray and the `leitung` service run as the logged-in
  user. Nothing runs as root.
- **Screenshots** are written only to a private `0700` directory; the target
  path is fixed and cannot be chosen by a caller.

Out of scope: a compromised AI Brain server or a compromised user account on
the local machine — both already have the access the harness would give.
