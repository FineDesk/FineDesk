# Security Policy / 安全策略

## Security Architecture

FineDesk enforces defense-in-depth across every layer of remote control:

1. **Network Access Boundary**:
   - The local FineDesk pairing / file / clipboard bridge (`TCP 47995`) strictly accepts connections only from loopback, Tailscale CGNAT (`100.64.0.0/10`), and optionally RFC 1918 private LAN addresses (when enabled by the user). Public Internet IPs and Clash Fake-IP (`198.18.0.0/15`) are rejected by default.
   - Optional emergency RDP firewall rules are scoped exclusively to `100.64.0.0/10`.
2. **Zero-Knowledge Short-Code Encryption**:
   - 8-digit pairing & invite codes derive separate `slot_id` and AES-256-GCM encryption keys via **Argon2id** with AAD binding. The relay server cannot decrypt payloads, inspect IPs, or enumerate valid codes.
3. **Host Credential Protection**:
   - Saved peer passwords and host bridge secrets are encrypted via Windows **DPAPI** (`CryptProtectData`).
   - Temporary assistance invites generate isolated one-time passwords and automatically revoke guest certificates upon session disconnect.
4. **Upstream Supply-Chain Integrity**:
   - Every upstream component (`Sunshine`, `Moonlight Portable`, `Tailscale`) is pinned by exact version and **SHA256** digest in [`manifests/upstream-lock.json`](./manifests/upstream-lock.json). Any hash mismatch aborts extraction/installation immediately.
5. **Hardened WebView CSP**:
   - Production builds enforce a strict Content Security Policy restricting scripts and frames to bundled local origins only.

## Supported Versions

| Version | Supported |
| :--- | :--- |
| `0.1.x` | Yes |

## Reporting a Vulnerability

If you discover a security vulnerability in FineDesk, please **do not** open a public issue with exploit details. Instead:

- Use **GitHub Private Vulnerability Reporting** under the **Security → Advisories** tab of `https://github.com/FineDesk/FineDesk`, or
- Open a minimal issue requesting a private contact channel without disclosing sensitive details.

We aim to acknowledge reports within 72 hours and ship a verified fix promptly.
