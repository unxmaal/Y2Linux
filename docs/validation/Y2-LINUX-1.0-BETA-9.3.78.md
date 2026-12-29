# Y2Linux 1.0 Beta 9.3.78: get skins on the player

Release `1.0.0-beta.9.3.78`, Y2Reborn `1.0.0-beta.9.3.78`, kernel `6.18.56-y2linux-1.0.0-beta.9.3.78`, update
sequence 24000, root `2026.08-platform-v1.358`. GitHub release `baseline-335` (build 335). Previous release:
[Beta 9.3.77](Y2-LINUX-1.0-BETA-9.3.77.md).

This report is written for people who use the player. A short technical appendix is at the end.

## In short

- **Get Skins** (Settings → Display & Skin → Skin): browse skins with pictures, download them over Wi-Fi, update and
  remove them. They go into the `Skins` folder, as before. The same skins are
  [on the website](https://schulzcode.github.io/Y2Reborn/skins/).
- A skin holds only pictures, fonts and layout, never programs. The player refuses files that were tampered with.
- A skin that keeps Reborn from starting twice in a row is set aside: Reborn starts in its own look, and the skin list says
  which skin it was. Select it to try it again.
- Three skins have new names: Winamp is now Green Display, Walkman is Tangerine, Zune is Lowercase. The skins that came
  with Reborn are all still there.
- On the "Couldn't Start" screen, an SD card changed just as the screen appears is noticed now.

## How it was tested

- The platform gate, the Reborn tests and the release image tests passed.
- On the developer's player, with test build 334 of the same store: a download with the screen off, an update of a skin on
  the SD card, a connection lost during an update (the old version stayed), removing the skin in use, two forced crashes in
  a row, and a download from the real website over Wi-Fi.
- With the release build itself (335), on the same player: installed over the air, healthy after the restart, and one skin
  downloaded from the website, used and removed.
- Not tried yet: a weak or dropping Wi-Fi on a real player, and a power-off right after the start.

## Updating

Settings → System → Software Update → **Update Now**. Your music, playlists, settings, Wi-Fi networks and Bluetooth
pairings stay. **Restore Previous System** (Settings → System → About, tap Version seven times, then Diagnostics) goes
back to the version you had.

## Known issues

- Everything listed for [Beta 9.3.77](Y2-LINUX-1.0-BETA-9.3.77.md#known-issues) still applies.

## Technical appendix

- The store is a signed catalogue (Ed25519) and packages checked by size and SHA-256, served as plain files by the website:
  `crates/reborn-store`, [SKIN-STORE.md](https://github.com/SchulzCode/Y2Reborn/blob/main/docs/SKIN-STORE.md).
- "Couldn't Start" read the SD card's presence after showing its screen, so a card changed in between was missed; found by a
  test that failed once. It reads it first now.
- Images built from Linux `f59b8f0b`, Reborn `dbfbc4b8`.
