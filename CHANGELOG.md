# Changelog

All notable changes to PC Drop are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-25

### Added
- **AirDrop receiver for Windows** using a user-mode register driver and custom Rust implementation for the **Intel Wireless-AC 3168** Wi-Fi card (requires wired Ethernet for internet; operates on 2.4 GHz channels).
- **Fast send over home Wi-Fi** for any 64-bit Windows 10 (version 2004 or later) or Windows 11 PC: scan a QR code from your iPhone camera and send photos, videos, files, or links over your local private network on port `8772`.
- **Liquid-glass tray pop-up** with GPU-backed screen refraction (falling back to frosted glass on older builds, rotated displays, or secondary GPUs), spring animation, and click-to-cancel progress ring.
- **Auto-open received items** in `Downloads\AirDrop` (up to 15 items at once; executables and scripts are revealed in Explorer and never launched automatically).
- **Device trust verification** using cryptographic device keys and signed account records, stored locally in `%LOCALAPPDATA%\PC Drop\my-devices.json`, with one-click **Always accept** and **Forget my devices**.
- **Single-file Windows installer** (`PC-Drop-Setup.exe`) that detects hardware capabilities, installs only what your PC supports, and cleanly restores the original Intel Wi-Fi driver on uninstall.

### Known Limits
- AirDrop support currently requires an **Intel Wireless-AC 3168** Wi-Fi card and a wired Ethernet connection; throughput is limited by 2.4 GHz channel rules (a 2.4 MB photo took about 15 seconds in testing).
- `PC-Drop-Setup.exe` is unsigned, so Windows SmartScreen may display an "unknown publisher" prompt.
- Fast send transfers are protected by your Wi-Fi encryption (no extra transport encryption layer) and restricted to local private-network subnets.
