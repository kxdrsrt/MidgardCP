# Security policy

## Supported versions

| Version | Supported |
|---|---|
| 0.1.x | ✅ |

Only the latest release receives fixes. Please update before reporting.

## Reporting a vulnerability

**Please do not open a public issue.** Report privately through GitHub:
[Security → Report a vulnerability](https://github.com/kxdrsrt/MidgardCP/security/advisories/new).

Include what you found, how to reproduce it (requests, configuration, version or commit), and what an attacker could
do with it. We aim to answer within 7 days. A fix and a GitHub security advisory follow as soon as possible;
you are credited unless you prefer not to be.

## Scope

In scope: this repository – the server, the web app, the companion SQL and NPC scripts, the container image and the
compose files.

Out of scope: rAthena itself, the game client, third-party services (payment providers, OAuth providers, SMTP), and
problems that need an already compromised server or a staff account doing what its permissions allow.

## Hardening

How MidgardCP protects accounts, sessions and the rAthena databases is described in
[docs/04-security.md](docs/04-security.md) (German). Operators should in particular keep `MIDGARD_SECRET_KEY` secret,
serve the site over HTTPS only, set `trusted_proxies` to their reverse proxy, require 2FA for staff (default) and
give MidgardCP the database users from `companion/sql/grants.sql` instead of root.
