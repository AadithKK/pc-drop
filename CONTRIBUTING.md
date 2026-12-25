# Contributing to PC Drop

Thanks for your interest in PC Drop!

## Reporting Issues

- **Bug reports**: Use the [Bug Report](.github/ISSUE_TEMPLATE/bug_report.yml) template and include your Windows build (`winver`), transfer method (AirDrop or Fast send), and steps to reproduce.
- **Wi-Fi card support**: AirDrop currently works only on the **Intel Wireless-AC 3168** card. If you want AirDrop support for another Wi-Fi chipset, use the [Wi-Fi Card Support](.github/ISSUE_TEMPLATE/wifi_card_airdrop.yml) template with your card's exact PCI ID.

## Building from Source

PC Drop is a Rust workspace built with the `x86_64-pc-windows-gnullvm` target and `llvm-mingw`.

In Git Bash:

```sh
cargo test --workspace
sh package.sh            # produces dist/PC-Drop-Setup.exe
```

To inspect what your PC supports without modifying drivers or firewall rules:

```powershell
.\installer\install.ps1 -CheckOnly
```

## Pull Requests

1. Keep changes focused and small.
2. Run `cargo test --workspace` before opening a PR.
3. Preserve all third-party licence files and attributions listed in [NOTICE.md](NOTICE.md).
4. Do not commit build artifacts (`target/`, `dist/`, `release/`), logs, keys, or personal data.
5. Do not add Apple or Intel logos, trademarks, or proprietary binaries without clear licence compatibility.

## Licence

By contributing, you agree that your contributions will be licensed under the [MIT License](LICENSE).
