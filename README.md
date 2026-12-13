<p align="center">
  <img src="docs/cover.png" alt="Purify stereo" width="100%">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-121315?style=for-the-badge&logo=windows&logoColor=white" alt="Windows">
  <img src="https://img.shields.io/badge/language-Rust-5E6AD2?style=for-the-badge&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/for-Discord%20Phoenix-5E6AD2?style=for-the-badge&logo=discord&logoColor=white" alt="Discord Phoenix">
  <img src="https://img.shields.io/badge/audio-510%20kbps%20%C2%B7%20stereo-121315?style=for-the-badge" alt="Audio">
  <img src="https://img.shields.io/badge/supports-Sunbird-5E6AD2?style=for-the-badge" alt="Supports Sunbird">
  <img src="https://img.shields.io/badge/license-MIT-121315?style=for-the-badge" alt="MIT">
</p>

<p align="center">
  <a href="#overview">Overview</a> &nbsp;&middot;&nbsp;
  <a href="#supported-discord-versions">Supported versions</a> &nbsp;&middot;&nbsp;
  <a href="#features">Features</a> &nbsp;&middot;&nbsp;
  <a href="#download">Download</a> &nbsp;&middot;&nbsp;
  <a href="#getting-started">Getting started</a> &nbsp;&middot;&nbsp;
  <a href="#build-from-source">Build from source</a> &nbsp;&middot;&nbsp;
  <a href="#project-structure">Project structure</a> &nbsp;&middot;&nbsp;
  <a href="#credits">Credits</a>
</p>

---

## Overview

Purify stereo gives your microphone real stereo sound in Discord Phoenix. Discord mixes the microphone down to
mono, even when you use a stereo interface. Purify keeps the left and right channels separate and sends them at up
to **510 kbps**.

**Purify supports [Sunbird](https://sunbird.tools).** It works whether you start Discord Phoenix normally or through
Sunbird.

You control it from a menu inside Discord. It starts with Windows, attaches to Discord Phoenix on its own, and does
not change any Discord files.

### What we developed

Purify is built on an open-source project, and we developed it further:

- **A new menu**, redesigned from scratch, with smooth text and edges at any screen scale.
- **A bitrate slider**, from 32 to 510 kbps. It was fixed at 510 before.
- **A sample rate slider**: 8, 16, 24 or 48 kHz.
- **Colours that follow the sound**: the level meters and the volume boost go from gray to blue to red as they rise.
- **Every Phoenix channel**: Stable, PTB, Canary and Development.
- **Sunbird support**: Purify supports Discord Phoenix started through [Sunbird](https://sunbird.tools), including its
  `DiscordDevelopment.exe` builds.
- **Our own releases**: updates come from this repository.

## Supported Discord versions

Purify supports every Discord Phoenix release channel on Windows:

| Discord | Checked with build |
|---|---|
| **Discord** (Stable) | 2.0.101321 |
| **Discord PTB** | 2.0.101505 |
| **Discord Canary** | 2.0.101588 |
| **Discord Development** | 2.0.101497 |
| **Discord through [Sunbird](https://sunbird.tools)** | 2.0.101321 |

It needs the Phoenix version of Discord. The older Discord app, the one without Phoenix, is not supported.

## Features

| | |
|---|---|
| **True stereo** | Two separate channels from your microphone to the people listening. |
| **Bitrate** | 32 to 510 kbps, changed live while you are in a call. |
| **Sample rate** | 8, 16, 24 or 48 kHz. |
| **Volume boost** | -12 to +30 dB, with a limiter that softens the peaks. |
| **Live meters** | Left and right levels, so you can see that the stereo is real. |
| **Encoder options** | CBR, CELT only, music signal, 20 kHz fullband, DTX off, precision and complexity. |
| **APM stereo guard** | Brings the stereo back if Discord's voice processing collapses it to mono. |
| **Supports Sunbird** | Attaches to Discord Phoenix when you start it through [Sunbird](https://sunbird.tools). |
| **Stays out of the way** | Starts with Windows with no console window. Hide the menu with one shortcut. |
| **Updates** | The menu tells you when a new release is out. Your settings are kept. |

## Download

Pick one. If you only want to use Purify, take the ready build.

| | For | File |
|---|---|---|
| **Ready build** | Using it right away | [Purify-win64.zip](https://github.com/MohmmedRad/Purify-Phoenix-Stereo/releases/latest/download/Purify-win64.zip) |
| **Source code** | Reading it, changing it, or building it yourself | [Purify-source.zip](https://github.com/MohmmedRad/Purify-Phoenix-Stereo/releases/latest/download/Purify-source.zip) |

## Getting started

### Requirements

- Windows 10 or 11, 64-bit
- Discord Phoenix: Stable, PTB, Canary or Development, started normally or through [Sunbird](https://sunbird.tools)
- A stereo microphone, audio interface or virtual mixer. A mono microphone works, but both sides will sound the same.

Nothing else needs to be installed.

### Install and run

1. Download `Purify-win64.zip`.
2. Right-click it and choose **Extract All**. Do not run it from inside the zip.
3. Run `install.bat` and accept the administrator prompt.
4. Close Discord completely: right-click its icon next to the clock, then **Quit Discord**.
5. Open Discord and join a voice channel. The Purify menu appears inside the window.

From then on it starts with Windows by itself.

> Windows may show a warning, because the exe is not signed and it loads a file into Discord. The full source is here
> if you want to check it or build it yourself.

### Set your microphone to stereo

**Windows** - press `Win+R`, type `mmsys.cpl`, then Recording, your microphone, Properties, Advanced:

- Choose **2 channel, 48000 Hz** (16 or 24 bit).

**Discord** - Settings, Voice & Video:

1. **Noise Suppression:** None
2. **Echo Cancellation:** Off
3. **Automatic Gain Control:** Off

### Sunbird

[Sunbird](https://sunbird.tools) is a separate project that starts Discord Phoenix with plugins. Purify works next to
it and needs no extra setup:

1. Install Purify as described above.
2. Close Discord completely.
3. Open Discord from the **Sunbird** shortcut and join a voice channel.

> Purify is not part of Sunbird. Report Purify problems here, not to Sunbird.

## Controls

| Control | What it does |
|---|---|
| `Alt+Shift+S` | Hides or shows the menu. |
| Click the title | Makes the menu smaller or bigger. |
| Drag the title | Moves the menu. The position is saved. |
| Double-click a slider | Puts it back to its default. |
| Click **Channels** | Turns stereo on or off. Leave the voice channel and join again to apply it. |

## Updating and removing

To update, run `update.bat` in `%LocalAppData%\Purify`. Your settings are kept.

To remove it, close Discord and run this in the folder you extracted:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1 -Uninstall
```

## Build from source

### Requirements

- Windows 64-bit
- [Rust](https://rustup.rs) 1.85 or newer
- Visual Studio Build Tools with **Desktop development with C++** (the Rust installer offers it)

### Build and install

Download `Purify-source.zip` and extract it, or clone the repository:

```powershell
git clone https://github.com/MohmmedRad/Purify-Phoenix-Stereo.git
cd Purify-Phoenix-Stereo
```

Then build it and install it:

```powershell
cargo build --release --workspace
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

This produces `Purify.exe` and `purify_hook.dll` in `target/release`. Restart Discord after installing.

Run the tests with `cargo test --workspace`.

## Troubleshooting

| Problem | What to do |
|---|---|
| The menu does not appear | Press `Alt+Shift+S`. If it is still missing, quit Discord completely and open it again. |
| The menu says **Dual mono** | Windows is recording one channel. Check [the microphone settings](#set-your-microphone-to-stereo). |
| It stopped after a Discord update | Wait for a new release here, or open an issue with your Discord version. |

<details>
<summary><b>Command-line options</b></summary>
<br>

| Command | What it does |
|---|---|
| `Purify.exe --console` | Opens a console and shows the live log. |
| `Purify.exe --verify <path>` | Checks that a Discord build is supported, without running it. |
| `Purify.exe --check-update` | Checks this repository for a newer release. |
| `Purify.exe --reset-config` | Puts every setting back to its default. |
| `Purify.exe --help` | Lists every option. |

</details>

## Project structure

```
.
|-- cli/            Purify.exe: finds Discord Phoenix and attaches to it
|-- hook/           purify_hook.dll: the audio hooks and the menu
|-- shared/         settings and the update check, used by both
|-- docs/           images and notices
|-- install.ps1     installer and uninstaller
`-- update.ps1      updater
```

## Disclaimer

Purify is not made or supported by Discord. Use it at your own risk.

## Credits

Thanks to [99f9](https://github.com/99f9) for [PhoenixStereo](https://github.com/99f9/PhoenixStereo), the original
project that Purify is built on.

Thanks to [BlueBee](https://github.com/1BlueBee) for helping with the changes and the development of Purify, and for
testing it with Sunbird.

Purify is released under the [MIT license](LICENSE). The original project's license is in
[THIRD-PARTY-NOTICES](docs/THIRD-PARTY-NOTICES.txt).

---

<p align="center">
  <sub>Purify stereo</sub>
</p>
