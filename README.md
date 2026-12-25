<p align="center">
  <img src="media/banner.svg" alt="PC Drop — Send photos, videos, files and links from iPhone, iPad or Mac onto Windows" width="100%">
</p>

<p align="center">
  <a href="https://github.com/AadithKK/pc-drop/releases/latest/download/PC-Drop-Setup.exe">
    <img src="https://img.shields.io/badge/Download%20PC--Drop--Setup.exe-Windows%2064--bit-0A66E8?style=for-the-badge" alt="Download PC-Drop-Setup.exe for Windows 64-bit" height="40">
  </a>
</p>

<p align="center">
  <img alt="Windows 10 2004+ / 11 64-bit" src="https://img.shields.io/badge/Windows-10%20(2004%2B)%20%2F%2011%20x64-1E293B?style=flat-square">
  <img alt="Built in Rust" src="https://img.shields.io/badge/Rust-1.88%2B-C2410C?style=flat-square&logo=rust&logoColor=white">
  <img alt="MIT License" src="https://img.shields.io/badge/Licence-MIT-0A66E8?style=flat-square">
  <a href="https://aadithkk.github.io/pc-drop/">
    <img alt="Project Website" src="https://img.shields.io/badge/Website-GitHub%20Pages-0F172A?style=flat-square">
  </a>
</p>

<p align="center">
  Send photos, videos, files and links from an iPhone, iPad or Mac straight onto a Windows PC.<br>
  Everything lands in <code>Downloads\AirDrop</code> and opens by itself, with nothing to install on the sending device.<br>
  Built in Rust with a GPU-refracted liquid-glass pop-up that springs out of your system tray.
</p>

<p align="center">
  <a href="#watch-the-trailer"><b>Watch the Trailer</b></a> ·
  <a href="#installing-it"><b>Install</b></a> ·
  <a href="#airdrop"><b>AirDrop</b></a> ·
  <a href="#fast-send-over-home-wi-fi"><b>Fast Send</b></a> ·
  <a href="#privacy--whose-devices-are-let-in"><b>Privacy</b></a> ·
  <a href="#how-its-built"><b>Architecture</b></a> ·
  <a href="#licence"><b>Licence</b></a>
</p>

---

> **Hardware note for AirDrop:** Direct **AirDrop** works only on Windows PCs with an **Intel Wireless-AC 3168** Wi-Fi card that are online by wired Ethernet, and is slow on that card (a 2.4 MB photo took about 15 s in testing). **Fast send over home Wi-Fi** works on any 64-bit Windows 10 (version 2004 or later) or Windows 11 PC.

## Two ways in

<p align="center">
  <img src="media/two-ways.svg" alt="Animation comparing AirDrop (Intel Wireless-AC 3168 + Ethernet) and Fast send over home Wi-Fi" width="100%">
</p>

| | AirDrop | Fast send |
| --- | --- | --- |
| **On the iPhone** | Standard share sheet → AirDrop → this PC | Scan a QR code once, then a web page or Share menu shortcut |
| **Which PCs** | Only PCs with an **Intel Wireless-AC 3168** card, online by cable | Any 64-bit Windows 10 (version 2004+) or Windows 11 PC |
| **Where it works** | Close by (direct wireless link) | On your home Wi-Fi network |
| **Measured speed** | Slow: 2.4 MB photo took ~15 s on one PC | Wi-Fi speed: 3 items took ~3 s on one PC |

---

## Watch the Trailer

<p align="center">
  <a href="https://aadithkk.github.io/pc-drop/trailer.html">
    <img src="media/pc-drop-trailer-preview.gif" alt="PC Drop 1080p 60 FPS trailer preview — click to watch with audio in your browser" width="92%">
  </a>
  <br>
  <sub><b>Click the preview above to watch the full 1080p 60 FPS trailer with audio right in your browser (<a href="https://aadithkk.github.io/pc-drop/trailer.html">open video player</a> · <a href="https://aadithkk.github.io/pc-drop/assets/pc-drop-trailer.mp4">direct MP4</a>).</b></sub>
</p>

---

## Real app screenshots

There is no main window. While a transfer arrives, a small liquid-glass pop-up springs out from the tray icon near the clock, bends what is behind it on the GPU, shows live progress, and springs back.

<p align="center">
  <img src="media/popup-flow.gif" alt="Animation of real PC Drop liquid-glass pop-ups: ask, transfer progress, photo saved, and incoming link" width="460">
</p>

<table>
  <tr>
    <td align="center" width="50%">
      <img src="media/popup-1-clean.png" alt="Real PC Drop pop-up asking to Decline, Accept, or Always accept a photo" width="90%"><br>
      <sub><b>1. Ask</b> — Decline, Accept, or Always accept</sub>
    </td>
    <td align="center" width="50%">
      <img src="media/popup-2-clean.png" alt="Real PC Drop pop-up showing live transfer progress ring" width="90%"><br>
      <sub><b>2. Receiving</b> — click the ring anytime to cancel</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="media/popup-3-clean.png" alt="Real PC Drop pop-up confirming Photo saved" width="90%"><br>
      <sub><b>3. Saved</b> — lands in <code>Downloads\AirDrop</code> and auto-opens</sub>
    </td>
    <td align="center" width="50%">
      <img src="media/popup-4-clean.png" alt="Real PC Drop pop-up for an unrecognised device sharing a link" width="90%"><br>
      <sub><b>4. Links</b> — unrecognised devices always ask first</sub>
    </td>
  </tr>
</table>

---

## Installing it

<p align="center">
  <img src="media/install-flow.svg" alt="Animation of the 2-step Windows installation flow for PC-Drop-Setup.exe" width="100%">
</p>

1. Download [**PC-Drop-Setup.exe**](https://github.com/AadithKK/pc-drop/releases/latest/download/PC-Drop-Setup.exe) from the latest release and open it.
2. Click **Install**, then **Yes**.

> **Windows SmartScreen note:** The installer is not signed by a commercial publisher, so Windows may say it protected your PC ("unknown publisher"). To continue, click **More info**, then **Run anyway**.

The installer checks what your PC supports and installs only what it can run. Without an Intel Wireless-AC 3168 card—or if your PC is online over Wi-Fi through that card—it installs **Fast send** alone and does not change your Wi-Fi driver.

You can check what your PC supports without changing anything by running:

```powershell
.\installer\install.ps1 -CheckOnly
```

### What installing for AirDrop changes

AirDrop uses Apple's wireless link (AWDL), which standard Windows Wi-Fi drivers cannot speak, so PC Drop drives the Intel 3168 card directly. When AirDrop is installed, the installer:

- Replaces Intel's driver on the 3168 card with a small user-mode driver (`pcdrop_regs`). While PC Drop is installed, that card cannot join Wi-Fi networks (Bluetooth keeps working).
- Signs that driver with a local certificate generated on your PC and trusts it in Windows. The private key is never saved, so nothing else can be signed with it.
- Adds a Windows service (`pcdrop-service`) that runs the radio, plus two Windows Firewall rules for direct neighbours (AirDrop's transfer port and discovery).

The 3168 card may only initiate transmissions on 2.4 GHz channels, and PC Drop respects that rule—which is why AirDrop transfers are slow on this card.

---

## AirDrop

1. On your iPhone: **Settings → General → AirDrop → Everyone for 10 Minutes**.
2. Share a photo, video, file, or link, tap **AirDrop**, and pick this PC.
3. The first time, click **Always accept** on the PC. Future transfers from that device arrive without prompting.

Received items are saved to `Downloads\AirDrop` and open automatically—links in your default browser, files in their usual app (up to 15 at once). Programs and scripts are only revealed in their folder and are never started automatically.

Click the tray icon near the clock for quick controls: received files, receiving toggle, Fast send, auto-open, sounds, and forgetting trusted devices.

---

## Fast send over home Wi-Fi

1. Click the PC Drop tray icon and choose **Fast send over home Wi-Fi**.
2. Scan the QR code with your iPhone's Camera, then pick photos or files on the page.
3. They transfer over your home Wi-Fi, save to `Downloads\AirDrop`, and open the same way. The page also shows how to add it to your Home Screen or Share menu.

- Works on your home network only. If AirDrop is also installed, Fast send starts off until you turn it on; on PCs without AirDrop, it is on from the start.
- The installer's firewall rule allows only your local subnet, only to `pcdrop.exe` on port `8772`, and only on networks Windows marks as **Private**.
- The page URL contains a secret key; anyone with that address on your local network can send files. Clicking **Forget my devices** rotates to a new key. Files are not encrypted beyond your Wi-Fi's own encryption.

---

## Privacy & whose devices are let in

A device name proves nothing, since anyone can rename their phone to match yours. PC Drop checks the cryptographic key the device presents, or the Apple account record it sends (which must be signed by the same authority as when you clicked **Always accept**). Every other device has to ask.

- Trusted device fingerprints and names are stored locally in `%LOCALAPPDATA%\PC Drop\my-devices.json`.
- Because an account record could be replayed by someone who previously received it, it is accepted only until a device returns with the same key.
- The radio service (`pcdrop-service`) runs as `SYSTEM` and never sees a file; the tray app (`pcdrop`) runs as the signed-in user. Only AirDrop's own traffic crosses the AWDL link, so nearby devices cannot reach anything else on your PC.

## The glass

Windows can blur what is behind a window, but cannot refract it. PC Drop captures the region of the screen directly behind the pop-up on the GPU—only while the pop-up is visible—and refracts it itself. Because of that, the pop-up is excluded from screenshots and screen recordings. Where screen capture is unavailable (Windows before version 2004, a rotated display, or a display on another GPU), it falls back to frosted glass.

---

## Removing it

Open **Settings → Apps → PC Drop → Uninstall**. If PC Drop took over your Intel 3168 card for AirDrop, it restores Intel's driver so Wi-Fi works as before. If Windows Update ever switches the card back to Intel's driver on its own, simply run the PC Drop installer again.

---

## How it's built

| Part | What it does |
| --- | --- |
| `crates/ac3168` | Drives the Intel Wireless-AC 3168 card: firmware, calibration, frames in and out |
| `vendor/owly-awdl` | AWDL, the peer-to-peer wireless link |
| `vendor/owly-airdrop` | AirDrop discovery, ask prompt, and transfer protocol |
| `crates/setup` | Single-file Windows installer that bundles the app, driver, and licences |
| `crates/pcdrop` | The radio service (`pcdrop-service`) and the system-tray app (`pcdrop`) |
| `driver` | Minimal user-mode register driver that lets the service reach the card |

<details>
<summary><b>Building from source</b></summary>

Requires Rust (`x86_64-pc-windows-gnullvm`, Rust 1.88+) and `llvm-mingw`. In Git Bash:

```sh
cargo test --workspace
sh package.sh            # builds dist/PC-Drop-Setup.exe
```

The user-mode driver is prebuilt in `driver/prebuilt`; `driver/build.sh` rebuilds it.

</details>

---

## Licence

MIT — see [LICENSE](LICENSE). PC Drop builds on several open-source projects and firmware packages; full credits and licence terms are listed in [NOTICE.md](NOTICE.md).

*AirDrop, iPhone, iPad and Mac are trademarks of Apple Inc. PC Drop is not made or endorsed by Apple or Intel.*
