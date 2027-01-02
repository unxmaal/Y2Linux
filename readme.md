# Y2Linux

Y2Linux is a replacement operating system for the Innioasis Y2 music player. It removes the stock Android system and
installs a small Linux system that does one job: playing music. The player software is
[Reborn](https://github.com/unxmaal/Y2Reborn), written for the Y2's click wheel.

It is for owners of a Y2 who want gapless playback, Cover Flow, audiobooks, Bluetooth with AAC and LDAC, and a device
that needs no account and no phone. Stock Android can be put back later.

<p align="center">
  <img src="docs/images/reborn-hero.png" alt="Reborn on the Y2 showing Home, Now Playing and Cover Flow" width="100%">
</p>

## Features

| Area | What the player does |
| --- | --- |
| Library | Artists, albums, songs, genres, composers, compilations and folders from 5.4 GB of internal storage and a microSD card (FAT32, exFAT, ext4). Tested with 120 000 songs. Search shows results while text is entered. |
| Formats | FLAC, ALAC, MP3, AAC/M4A, Opus, Ogg Vorbis, WAV, AIFF, APE, WavPack. WMA and DSD are not supported. |
| Playback | Gapless playback, crossfade, an editable queue, playlists (`.m3u`, `.m3u8`), favorites, lyrics. |
| Sound | Five-band equalizer, profiles for 48 headphones (AutoEq), volume normalization (ReplayGain), three headphone levels, internal speaker. |
| Wireless | Bluetooth headphones (SBC, AAC, LDAC), internet radio, music copying over Wi-Fi, Last.fm. FM radio on Y2 revisions whose hardware receives it. |
| Spoken word | Audiobooks and podcast files with chapters, a saved position and a speed per book, and a sleep timer. |
| Appearance | 23 skins. More can be copied onto the player or taken from the skin store on it. |
| Power | Deep sleep with the screen off; Power wakes the player in about half a second. |

## What this fork adds

This repository is a fork of [SchulzCode/Y2Linux](https://github.com/SchulzCode/Y2Linux), based on its 1.0 Beta 10.6.
The picture compares the two as of 2 January 2027.

<p align="center">
  <img src="docs/images/fork-features.png" alt="Two boxes of features side by side, upstream and this fork. Both: Cover Flow, audiobooks, podcasts, videos, For You mixes, lyrics, internet and FM radio, Bluetooth, equalizer, sleep timer, Last.fm, skins, skin store. Only upstream: app store, app sandbox, app toolkit. Only this fork: star ratings, smart playlists, podcast feeds, visualizers, photos, voice memos, alarm clock, stopwatch and timer, Hold lock, composers, Tailscale access, updates over SSH, a player without root." width="100%">
</p>

- **In the player:** star ratings, smart playlists, podcast feeds, visualizers, photos, voice memos, alarms, a stopwatch
  and timer, and a lock for the buttons. Instructions are in the [Reborn readme](https://github.com/unxmaal/Y2Reborn#using-each-feature).
- **In the system:** Reborn runs without root rights, the player can be reached over Tailscale, and an image can be
  installed over SSH.
- **In the build:** the image is put together in layers with Docker's buildx on the building computer. A new build repeats
  only the layers that changed. Docker is not part of the image and does not run on the player.

The [changelog](CHANGELOG.md) lists every change, the pull request it came from, and which changes have run on a Y2.
Those under "Not in an image yet" have been tested on a computer only.

## Install

Installing erases stock Android and its user data. Copy music and other files off the player first.

There are two images to choose from:

| Image | How to get it | Contains this fork's changes |
| --- | --- | --- |
| Upstream's release | [Download it](https://github.com/SchulzCode/Y2Linux/releases/latest) | No |
| This fork's image | [Build it](#build-an-image); this fork publishes no releases | Yes |

**Required:** a computer with Windows or Linux, a USB cable, SP Flash Tool v5.2032, and the Innioasis Y2 firmware package
v3.2.0. The Innioasis package supplies the Wi-Fi and Bluetooth firmware and is also the way back to stock, so keep it.

1. In SP Flash Tool, choose **Download Only** and load `MT6582_Android_scatter.txt` from the Y2Linux package.
   Never use *Format All + Download*, *Firmware Upgrade* or *Write Memory*.
2. Click **Download**, then connect the switched-off player by USB. Wait for "Download OK".
3. Unplug the player and press Power. It sets up its storage and starts Reborn.
4. Hold Power and choose **Restart** once, so that internal storage gets its full size.
5. Connect the player to the computer and copy `system.img` from the Innioasis package into the player's **Firmware**
   folder. The player takes the Wi-Fi and Bluetooth firmware from it and deletes the copy.

The [install guide](docs/INSTALL.md) has each step in full, the partitions that are written, and what the error codes at
the start mean.

## Use

**Copy music.** Connect the player by USB. It appears as a media device (MTP) with *Internal Storage* and *SD Card*; any
folder layout works. Without a cable, use Settings › Library › Wi-Fi Share and open the address it shows in a browser.

**Controls.**

| Control | Action |
| --- | --- |
| Turn the wheel | Moves through a list; changes the volume on Now Playing |
| Select (centre) | Opens or plays the row. On Now Playing it moves through the song |
| Hold Select | Opens the options of a song, or explains a setting |
| Back | Returns to the page before |
| Power | Turns the screen off or on |
| Hold Power | Opens the Quick Menu: Wi-Fi, Bluetooth, brightness, sleep timer, Lock, Restart, Power Off |
| Hold Power for about 10 seconds | Restarts a player that does not respond |

Every other button can be changed under Settings › Buttons & Wheel › Buttons ([guide](docs/BUTTONS.md)).

<p align="center">
  <img src="docs/images/reborn-browse.png" alt="Music, an album page and live search results" width="100%">
  <br><em>Music, an album and search</em>
</p>

<p align="center">
  <img src="docs/images/reborn-settings.png" alt="Settings, the sound output page and a software update downloading" width="100%">
  <br><em>Settings, sound output and a software update. The pictures are drawn by Reborn's own code with sample music.</em>
</p>

## Using each feature

Playing, browsing and appearance are described in the
[Reborn readme](https://github.com/unxmaal/Y2Reborn#using-each-feature). This section covers the system.

### Wi-Fi Share

1. Connect the player to Wi-Fi under Settings › Wi-Fi.
2. Open Settings › Library › Wi-Fi Share. The page shows a QR code, an address and a six-digit code.
3. Open the address on a phone, tablet or computer in the same network and enter the code.

Sharing runs only while that page is open ([guide](docs/WIFI-SHARE.md)).

### SD card and storage

Settings › Library › Storage shows what uses the space. A card formatted as FAT32, exFAT or ext4 is read when it is
inserted. Settings › Library › Scan for Music reads every folder again ([guide](docs/STORAGE.md)).

### Headphones, speaker and equalizer

Settings › Sound holds the equalizer, volume normalization, balance and output. The headphone jack, the speaker and each
Bluetooth device keep an equalizer of their own. Headphone level and DAC filter are under Output
([guide](docs/HEADPHONE-OUTPUT.md)).

### FM radio

Wired headphones are the antenna. The first Y2 revision contains the tuner but receives no stations; no software changes
that ([guide](docs/FM-RADIO.md)).

### Updates

In upstream's releases, Settings › System › Software Update installs signed images over Wi-Fi. An image of this fork names
no update source, so that page finds nothing. Such an image is updated in one of two ways:

- **Over SSH**, with `tools/update/over_ssh.py`. It signs the image on the computer, copies it, restarts the player and
  reports which image runs. The player must already trust the signing key and hold the matching SSH key.

  ```sh
  python3 tools/update/over_ssh.py check PLAYER out/package --key KEY_FILE --key-id KEY_NAME
  python3 tools/update/over_ssh.py install PLAYER out/package --key KEY_FILE --key-id KEY_NAME
  ```

- **By cable**, with SP Flash Tool and `MT6582_preserve_data_scatter.txt`, which keeps settings and library.

An image that does not start is replaced by the previous one. Settings › System › Diagnostics ›
Restore Previous System goes back by hand ([how updates work](docs/RECOVERY-AND-UPDATES.md)).

### Tailscale

Settings › Tailscale connects the player to a tailnet for one hour or until it is switched off. Sign in by scanning the
code on the page. The connection is off until it is switched on. It accepts SSH only, and SSH needs a key on the player.

### SSH over USB

An image packaged with an SSH public key accepts root logins at `10.42.0.1` over the USB cable. The computer's side needs
the address `10.42.0.2/24` ([instructions](docs/INSTALL.md#developers-ssh-over-usb)). Upstream's release contains no key.

### Error reports

Settings › System › Error Reports saves a report with personal data removed, or sends it when that is switched on
([what a report contains](docs/ERROR-REPORTS.md)). Automatic reports reach a maintainer only from an image built with an
upload key.

### Going back to stock

Flash the Innioasis package with SP Flash Tool ([instructions](docs/INSTALL.md#going-back-to-stock)). Copy music off
first: stock Android has to format the storage again.

## Known issues

- **Hardware tested:** one revision has been tested closely. Both screen types (GC9503V and ST7701S) are supported.
- **Sleep current:** about 2 mA overnight, estimated by upstream from the battery voltage. Stock uses about 1.3 mA.
- **Power-off during playback:** some players turned off by themselves. The cause is not known. Start the player again
  and save an error report.
- **Bluetooth after a pause:** AirPods Pro disconnect once when a pause lasts more than about 20 seconds, and reconnect
  within seconds.
- **Speaker volume:** the speaker uses the headphones' volume setting. Start low the first time.
- **Internet radio:** stations that stream only in HLS, such as the BBC, do not play.
- **SD card as a USB stick:** experimental, and tried with Linux only.

The technical list is in the [current platform state](docs/CURRENT_PLATFORM_STATE.md). Report a problem
with this fork in [its issues](https://github.com/unxmaal/Y2Linux/issues), and to
[upstream](https://github.com/SchulzCode/Y2Linux/issues) only if it also occurs with upstream's release.

## Supported hardware

The Innioasis Y2 with board `eastaeon82_wet_kk`, MediaTek MT6582 and 7.8 GB eMMC, as shipped with firmware v3.2.0 FM
(2026-08-13). A Y2 with another board, storage size or partition table is not supported. Y2Linux does not write the
bootloaders, calibration or factory partitions.

## Development

### Build an image

The build needs Linux x86_64, about 15 GB of free disk, Rust 1.99.0 and the packages listed in
[BUILDING](docs/BUILDING.md#1-host-requirements). Y2Reborn must lie next to Y2Linux.

```sh
git clone https://github.com/unxmaal/Y2Linux.git
git clone https://github.com/unxmaal/Y2Reborn.git
cd Y2Linux
python3 tools/build/prepare.py
python3 tools/production/build.py --output out/y2-build
```

The same image can be built in layers with Docker's buildx, which repeats only what changed since the last build. It runs
on the building computer only and needs a rootless docker under the context name `rootless`:

```sh
python3 tools/image/fetch.py
python3 tools/image/build.py --linux . --reborn ../Y2Reborn --contexts out/contexts --out out/image \
    --package out/package --stock INNIOASIS_FOLDER --public-key SSH_KEY.pub
```

Commit all changes first: both builds take the sources from commits. A package made with an SSH key is personal and is
not to be shared. [BUILDING](docs/BUILDING.md) covers packaging, the recovery image, build times and releases.

### Test

```sh
tools/development/host-tests.sh        # the platform's tests, on the host
tools/development/platform-gate.sh     # must print GATE OK before a commit
```

Tests on a computer do not cover display, sound, radio or power. Those need a Y2.

### Contribute

Pull requests of any kind and size are welcome, without an issue or approval first. See [CONTRIBUTING](CONTRIBUTING.md)
and the [coding standard](docs/CODING-STANDARD.md). Documentation starts at
[docs/README.md](docs/README.md).

### Components

| | 1.0 Beta 10.6 (Baseline 384) |
| --- | --- |
| Git tag (both repositories) | `baseline-384` (previous: `baseline-383`), in upstream's repositories |
| Release / kernel | `1.0.0-beta.10.6` / `6.18.71-y2linux-1.0.0-beta.10.6` (Linux 6.18 long-term line) |
| Root filesystem | `2026.08-platform-v1.404` (Buildroot 2026.08.3) |
| Platform | `y2-platform` (Rust 1.99): battery, sleep, Wi-Fi, Bluetooth, storage, update, USB and report services |
| Player | Y2Reborn 1.0.0-beta.10.6 (Rust 1.99, OpenGL ES on the Mali-400 GPU through DRM and Lima, FFmpeg, SQLite) |
| Bluetooth codecs | SBC, AAC (fdk-aac-free) and LDAC |
| Main components | GCC 15.3 / glibc 2.44, Mesa 26.2.8, FFmpeg 9.0.3, BlueZ 5.88, OpenSSL 4.0.4 |
| Upstream's release | Y2Linux `51e7416f`, Y2Reborn `a030e678` ([Beta 10.6 report](docs/validation/Y2-LINUX-1.0-BETA-10.6.md)) |

### Source tree

| Path | Contents |
| --- | --- |
| `kernel/` | Kernel configuration, device tree, platform drivers and the patches applied to Linux 6.18 |
| `buildroot/` | Buildroot external tree: defconfig, board overlays, local packages |
| `initramfs/` | Boot-time rescue and handover to the internal root filesystem |
| `platform/` | `y2-platform`, the on-device platform service and CLI ([CONTRACT.md](platform/CONTRACT.md)) |
| `tools/build/` | Locked, network-isolated kernel build environment (bubblewrap) |
| `tools/image/` | The layered build with Docker's buildx |
| `tools/production/` | Production build, packaging, validation and releases |
| `tools/update/` | Signing and updates over SSH |
| `tools/host/` | Tools for a computer connected to the player |
| `tools/connectivity/` | Wi-Fi and Bluetooth services, stock firmware provisioning |
| `tests/` | Test suites that run on a computer |
| `docs/` | Documentation |

## Licence

Each source file carries its own SPDX licence identifier. The kernel drivers and patches are GPL-2.0; Y2Reborn is MIT.
MediaTek's radio firmware is proprietary. It is not in this repository or in upstream's images: each player takes it from
its owner's copy of the Innioasis package ([why](docs/INSTALL.md#why-the-innioasis-package)).

This project is not affiliated with Innioasis or MediaTek. Flashing replaces the stock system and is done at the owner's
own risk.
