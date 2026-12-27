# Y2Linux 1.0 Beta 9.3.73: SD cards that lost their music, long audiobooks, queueing songs

Release `1.0.0-beta.9.3.73`, Y2Reborn `1.0.0-beta.9.3.73`, kernel `6.18.56-y2linux-1.0.0-beta.9.3.73`, update
sequence 23100, root `2026.08-platform-v1.349`. GitHub release `baseline-326` (build 326). Previous release:
[Beta 9.3.72](Y2-LINUX-1.0-BETA-9.3.72.md).

This report is written for people who use the player. A short technical appendix is at the end.

## In short

- **A card named on a Mac works again.** The player took the way macOS writes a FAT32 card's name for damage.
  (Y2Linux #201)
- **A card with real errors plays its music.** Settings said "Playing only", but the library stayed empty: the read-only
  mode that was meant for such cards never reached the library. Repair SD Card or a computer still fixes the card.
  (Y2Linux #201)
- **A slow card is no longer lost.** A card that needed more than three seconds to open was left out, and putting it in
  again didn't help. The player now waits longer and tries again. (Y2Linux #191)
- **Audiobooks with a thousand files or more scroll smoothly.** The work for one wheel step no longer grows with the
  number of chapters. (Y2Linux #192)
- **Queue several songs without losing your place.** On Up Next, **Play Next** and **Add to Queue** now go on to the song
  after the one you picked instead of up to the queue. (Y2Linux #193)
- **A FLAC no longer stops with an error when you resume or seek close to its end.** (Y2Reborn #318, by jonasevcik)
- **Bluetooth reads On right after the screen wakes**, not Off for a second or two. (Y2Reborn #327, by jonasevcik)
- **Chapters that couldn't be read once are read again** the next time you open the book. (Y2Reborn #276)
- For people who build Y2Linux themselves: a fresh checkout builds again, and keeps doing so when Alpine Linux replaces
  its packages. (Y2Linux #196)

## How it was tested

- The platform gate, the Reborn tests and the release image tests passed.
- The card messages were taken from the real file system checker on a test image and from two players' reports. A mount
  that ends too late, a card swapped while it mounts and repeated failures were tested in the test programs.
- The chapter list was timed with 600, 1,040 and 1,600 files on a computer, for a stopped and a playing book.
- The FLAC error was reproduced with test files on a computer.
- **This version has not run on a real player yet.** The developer's player was not available. If an SD card behaves worse
  than before, please send an error report; **Restore Previous System** (below) takes you back.

## Updating

Settings → System → Software Update → **Update Now**. Your music, playlists, settings, Wi-Fi networks and Bluetooth
pairings stay. **Restore Previous System** (Settings → System → About, tap Version seven times, then Diagnostics) goes
back to the version you had.

## Known issues

- Everything listed for [Beta 9.3.72](Y2-LINUX-1.0-BETA-9.3.72.md#known-issues) still applies.
- An MP3 whose only tags are APE tags shows its file name instead of title and artist.

## Technical appendix

- F94: `FAT_LINES` lacked fsck.fat's four boot-sector label lines (three from PR #202 by jay23606, one from report
  e568198f), so such a card was admitted as `Degraded`/`read_only`. Reborn's `sd_claim_matches` took only `Ready` claims:
  all seven reports with a read-only card list no SD source.
- F95: `media mount` wrote its claim only when `mount` ended within 3 s and a new `blkid` within 1 s. Report 9992b329 (check
  8.4 s instead of 0.4 s) has `/media/sd` mounted without a claim; which limit was hit is not recorded. Now 30 s and 10 s,
  the mount table decides, the card is compared by its disk sequence number, a swapped card is unmounted, and `reconcile`
  tries a failed mount up to five times.
- #192: `Ui::rows` built every chapter row several times per wheel step. Host, 1,600 files: 1,831 µs before, 1 µs after for
  a stopped book, 47 µs for the last file of a playing one.
- #318: `avformat_seek_file` fails at some FLAC positions ("read_timestamp() failed in the middle"); the seek is repeated 1,
  3 and 9 s earlier and the lead is trimmed.
- #196: `Y2Linux-build-packages-<lock>.tar` holds the 72 locked Alpine packages; `tools/build/prepare.py` takes what
  answers 404 from it, checked against the lock's SHA-256.
- Images built from Linux `91854a32`, Reborn `59302735`.
