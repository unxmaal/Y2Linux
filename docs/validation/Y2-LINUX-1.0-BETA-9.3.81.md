# Y2Linux 1.0 Beta 9.3.81: a start screen can be chosen again

Release `1.0.0-beta.9.3.81`, Y2Reborn `1.0.0-beta.9.3.81`, kernel `6.18.56-y2linux-1.0.0-beta.9.3.81`, update
sequence 24900, root `2026.08-platform-v1.367`. GitHub release `baseline-344` (build 344). Previous release:
[Beta 9.3.80](Y2-LINUX-1.0-BETA-9.3.80.md).

This report is written for people who use the player. A short technical appendix is at the end.

## In short

A small release for people who start the player with something other than Reborn (Y2Linux #207).

- **Start with the Player works again after Reborn took over.** When a start screen keeps stopping, or doesn't report
  within 30 seconds that it is ready, Reborn takes over. Choosing the start screen again did nothing until the player was
  restarted; now it starts right away.
- **Home > Apps says why Reborn took over**, for example "Launcher didn't say it was ready, so Reborn took over."
- The list of apps stays when the player misses one answer while refreshing it.

## How it was tested

- The platform gate, the Reborn tests and the release image tests passed, with a new test for a start screen that is given
  up and chosen again.
- With the release build itself (344), on the developer's player: installed over the air and healthy after the restart. A
  test start screen that never reports that it is ready was replaced by Reborn after 30 seconds and stayed in the list.
  Chosen again, now reporting, it started at once and was still running 39 seconds later.
- **Not tested on a player:** the new sentence in Home > Apps (its wording is checked by a test), and the app that was
  reported in #207 itself. That the app was missing from the list could not be reproduced.

## Updating

Settings → System → Software Update → **Update Now**. Your music, playlists, settings, Wi-Fi networks, Bluetooth
pairings and apps stay. **Restore Previous System** (Settings → System → About, tap Version seven times, then
Diagnostics) goes back to the version you had.

## Known issues

- Everything listed for [Beta 9.3.80](Y2-LINUX-1.0-BETA-9.3.80.md#known-issues) still applies.

## Technical appendix

- `app home --id` passes the id to the session, which lifts "the default home only" for the home the owner chose and
  forgets its last failure. An installed home has to send `{"op":"ready"}`:
  [PROGRAMS.md](../developer/PROGRAMS.md#the-session-socket).
- Images built from Linux `5398c12a`, Reborn `f75a24ee`.
