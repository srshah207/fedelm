# Security Policy

## Supported Versions

| Version | Supported |
|---|---|
| `0.2.x` | Yes |
| `< 0.2.0` | No (upgrade to latest release) |

## Reporting a Vulnerability

Please do **not** open a public GitHub issue for security vulnerabilities.

Instead, use GitHub **Security Advisories** (*Security -> Report a vulnerability*) on the repository and include:

1. Affected version and operating system.
2. Reproduction steps using synthetic placeholder credentials only.
3. Expected vs. actual security impact.

We aim to acknowledge reports within 72 hours and ship a fix promptly for confirmed issues.

## Threat Model & Protections

- **OS Vault Storage:** All 6 per-provider secrets (`mac`, `password`, `serial_number`, `device_id`, `device_id2`, `signature`) and 2 OpenSubtitles secrets (`api_key`, `password`) are stored in the OS native vault via `keyring` (macOS Keychain, Windows Credential Manager, Linux Secret Service). SQLite stores non-secret metadata and boolean presence flags only.
- **RAM-Only Session Tokens:** Stalker bearer tokens and OpenSubtitles JWTs are wrapped in `secrecy::SecretString` and never persisted to SQLite, checkpoints, or log files.
- **Zero Secret Argv Flags:** CLI parsers explicitly exclude `--mac`, `--password`, `--sn`, `--device-id`, `--device-id2`, `--signature`, and `--api-key` to keep secrets out of `ps`, Task Manager, and shell history.
- **Credential-Isolated HTTP Clients:** Media CDN fetches and OpenSubtitles subtitle downloads use separate HTTP clients with zero portal cookies, bearer tokens, or API keys forwarded.
- **SSRF & Tool Whitelisting:** OpenSubtitles `/login` `base_url` redirects are restricted strictly to `*.opensubtitles.com` hostnames; `FFmpeg` invocations enforce `-protocol_whitelist file` and explicit `-format_whitelist`.
- **Memory & Supply-Chain Hardening:** `#![forbid(unsafe_code)]`, `unwrap_used = "deny"`, `gitleaks` secret scanning, and `cargo-deny` advisory/license/ban/source verification.

## Out of Scope

- Compromise of the user's own OS account or unlocked keychain daemon.
- Third-party Stalker portal availability or TLS misconfiguration when the user explicitly opts into `allow_insecure_http`.
