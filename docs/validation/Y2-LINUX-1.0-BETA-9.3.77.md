# Y2Linux 1.0 Beta 9.3.77: the brightness slider keeps up with the wheel

Release `1.0.0-beta.9.3.77`, Y2Reborn `1.0.0-beta.9.3.77`, kernel `6.18.56-y2linux-1.0.0-beta.9.3.77`, update
sequence 23800, root `2026.08-platform-v1.356`. GitHub release `baseline-333` (build 333). Previous release:
[Beta 9.3.76](Y2-LINUX-1.0-BETA-9.3.76.md).

This report is written for people who use the player. A short technical appendix is at the end.

## In short

- **The brightness slider no longer lags or jumps**, in the Quick Menu and in Settings. The player saved its whole state,
  the queue included, at every step of the wheel before it drew the next picture. (Y2Linux #205)
- The same is fixed for the Letters sliders, Balance, and the equalizer's bands while the equalizer is off.

## How it was tested

- The platform gate, the Reborn tests and the release image tests passed.
- On the developer's player, ten wheel steps on the Quick Menu's brightness: 20 forced writes to storage and 1.35 s before, none and 0.78 s now.
- The person who reported it has not tried this version yet.

## Updating

Settings → System → Software Update → **Update Now**. Your music, playlists, settings, Wi-Fi networks and Bluetooth
pairings stay. **Restore Previous System** (Settings → System → About, tap Version seven times, then Diagnostics) goes
back to the version you had.

## Known issues

- Everything listed for [Beta 9.3.76](Y2-LINUX-1.0-BETA-9.3.76.md#known-issues) still applies.
- A slider's last change is saved within about 15 seconds or at power-off. If the battery runs empty in that time, it is
  lost.

## Technical appendix

- #205: `SetBrightness`, `SetFastScroll`, `SetBalance` and `SetEqBandGain` (equalizer off) wrote and fsynced `session.json` on the
  main loop at every step. They only mark the session as changed now, as the volume does; the 15 s checkpoint and shutdown
  write it.
- Images built from Linux `614f31a1`, Reborn `22dcc069`.
