# What PC Drop is built from

PC Drop itself is under the MIT licence (`LICENSE`). It includes or builds on:

| What | Where | Licence |
| --- | --- | --- |
| [owly](https://github.com/t4t5/owly), the AWDL and AirDrop protocols | `vendor/owly-awdl`, `vendor/owly-airdrop`, changed to run on Windows | MIT, `vendor/LICENSE` |
| [OpenBSD's iwm driver](https://github.com/openbsd/src/blob/master/sys/dev/pci/if_iwm.c): register names and the order in which the card is started | `crates/ac3168` | ISC and BSD, `crates/ac3168/licenses/LICENSE.openbsd-iwm` |
| Intel's firmware for the 3168, version 29, unchanged | `crates/ac3168/firmware` | Intel's own, `LICENCE.iwlwifi_firmware` beside it |
| The register driver of [winawdl](https://github.com/raph559/winawdl), adapted | `driver` | MIT, `driver/LICENSE.winawdl` |
| [Wintun](https://www.wintun.net) 0.14.1, the prebuilt and signed `wintun.dll`, unchanged | `vendor/wintun` | Wintun's own, `LICENSE.txt` beside it |
| [QR Code generator](https://www.nayuki.io/page/qr-code-generator-library) by Project Nayuki, unchanged | from crates.io | MIT |

The Rust libraries it links are listed in `Cargo.lock`; all are under MIT,
Apache-2.0, ISC, BSD or similar terms.

AirDrop is a trademark of Apple Inc. PC Drop isn't made or endorsed by Apple or
Intel.
