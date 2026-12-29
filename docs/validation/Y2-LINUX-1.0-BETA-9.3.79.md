# Y2Linux 1.0 Beta 9.3.79: the right cover in mixed folders

Release `1.0.0-beta.9.3.79`, Y2Reborn `1.0.0-beta.9.3.79`, kernel `6.18.56-y2linux-1.0.0-beta.9.3.79`, update
sequence 24200, root `2026.08-platform-v1.360`. GitHub release `baseline-337` (build 337). Previous release:
[Beta 9.3.78](Y2-LINUX-1.0-BETA-9.3.78.md).

This report is written for people who use the player. A short technical appendix is at the end.

## In short

- **Wrong covers fixed**: with songs of several albums in one folder, a single picture there (such as `folder.jpg`)
  showed for all of them. Now each song's own cover comes first. A folder with one album still uses its folder picture.
  (Y2Reborn #323)
- **Get Skins without Wi-Fi**: new skins were grey and had no picture, without a clear reason. Now **Connect to Wi-Fi**
  stands at the top of the list and in place of the download.
- A skin's picture loads by itself once Wi-Fi is back.

## How it was tested

- The platform gate, the Reborn tests and the release image tests passed.
- On the developer's player, with test build 336 of the same code: the MP3 from the report beside an unrelated
  `folder.jpg` showed the wrong cover on Beta 9.3.78 and its own cover now. Get Skins was tried without Wi-Fi, and with
  Wi-Fi coming back while a skin's page was open.
- With the release build itself (337), on the same player: installed over the air and healthy after the restart.
- The person who reported the covers has not tried this version yet.

## Updating

Settings → System → Software Update → **Update Now**. Your music, playlists, settings, Wi-Fi networks and Bluetooth
pairings stay. **Restore Previous System** (Settings → System → About, tap Version seven times, then Diagnostics) goes
back to the version you had.

## Known issues

- Everything listed for [Beta 9.3.78](Y2-LINUX-1.0-BETA-9.3.78.md#known-issues) still applies.
- A song without a cover of its own still gets the folder's picture, also in a mixed folder.

## Technical appendix

- #323: `albums::mark_shared_folders` marks the songs of a folder with more than one album title when the library loads
  (`Track::shared_folder`); the thumbnail worker and the player's own cover then try the embedded picture first.
- A picture of the store that failed is asked for again after five seconds while its page is open and Wi-Fi is there.
- Images built from Linux `23e25318`, Reborn `759de83a`.
