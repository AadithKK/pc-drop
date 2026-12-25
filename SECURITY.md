# Security Policy

## Supported Versions

| Version | Supported |
| --- | --- |
| `0.1.x` | Yes |

## Reporting a Vulnerability

Please report security issues using **GitHub Private Vulnerability Reporting** on this repository:

1. Go to the **Security** tab of `AadithKK/pc-drop`.
2. Click **Advisories** -> **Report a vulnerability**.
3. Include the affected component (e.g. `pcdrop-service`, `pcdrop`, `ac3168`, `Fast send`, or installer), Windows version, and steps to reproduce.

Please do **not** open a public issue for security vulnerabilities.

## Scope & Architecture Notes

- The AirDrop radio service (`pcdrop-service`) runs as `SYSTEM` to talk to the Wi-Fi card and never handles received files.
- The tray app (`pcdrop`) runs as the signed-in user and writes received files to `Downloads\AirDrop`. Programs and scripts are never executed automatically.
- Fast send listens on port `8772` with a Windows Firewall rule restricted to the local subnet on Private networks only, gated by a per-install key in the URL.
- Device trust records are stored locally in `%LOCALAPPDATA%\PC Drop\my-devices.json`.
