# Security Policy

Agentacle handles API keys and sits on the request path between coding agents and model providers, so security reports are taken seriously.

## Supported versions

Security fixes are released for the latest published version. Please upgrade before reporting, if you can.

## Reporting a vulnerability

**Do not open a public issue for a security problem.**

Report privately through GitHub: [Report a vulnerability](https://github.com/yunbaozhou/agentacle/security/advisories/new).

Please include:

- the Agentacle version and operating system;
- what an attacker can do and under which conditions;
- steps or a proof of concept to reproduce it;
- any suggested fix.

Remove real API keys, tokens and private paths from logs and screenshots.

You can expect an acknowledgement within 7 days. Once a fix is available, the advisory is published together with the release, with credit to the reporter unless you prefer otherwise.

## Scope

In scope, for example:

- reaching the local gateway from a non-loopback origin, or without its token;
- leaking provider API keys, gateway tokens or prompt content to logs, the database, the web view or another process;
- unsafe writes to an agent's configuration files, or backups that cannot be restored;
- privilege or path problems in the installer hooks and PATH shims.

Out of scope:

- issues that require an attacker who already controls the user's account on the machine;
- vulnerabilities in the agents or model providers themselves — report those to their vendors;
- missing code signing on installers (known; see the install guide).

## Design notes

How secrets, the gateway and configuration writes are protected is described in [docs/security.md](docs/security.md).
