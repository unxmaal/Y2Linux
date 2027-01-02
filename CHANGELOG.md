# Changelog

What this fork changed in Y2Linux, on top of [SchulzCode/Y2Linux](https://github.com/SchulzCode/Y2Linux) 1.0.0-beta.9.3.71 (19 December 2026). Upstream's own changes are not repeated here. The music player has [its own changelog](https://github.com/unxmaal/Y2Reborn/blob/main/CHANGELOG.md).

- Each part is one test image, newest first, with the day it was built. The letters are this fork's own; no public release has been made from it yet.
- Numbers lead to the pull request with the details and the tests.
- Every change is tested by programs, most images also in an emulator. **On a Y2** says what was seen on a real player.

## Not in an image yet

- Bluetooth checks more of what other devices send. BlueZ reads odd or endless answers about a device's services, and odd Bluetooth LE answers, without hanging or ending, and the kernel keeps a Bluetooth channel only on a link as secure as the channel needs. Headphones and cars connect as before. (#N)
- While you pair a device, other devices' questions are refused and the player is hidden from them. A yes counts only for the question that was shown, and a device just let in gets only its sound and its buttons without another question. A device you never let in no longer leads to Bluetooth being switched off and on. (#N)
- The player goes on when something is wrong with a card. An ext4 card with an error is no longer written to, plays on, and is shown as read-only with Repair. The check of a card has a memory limit: 1 TB cards are checked as before, and a card that needs more than the player has stays read-only and counts as not checked. A repair starts only when it can go to its end. Over USB, files that a computer deletes or replaces no longer take memory until the cable is pulled, and looking up a song's tags ends after a fixed time. (#N)
- Music over Bluetooth is no longer broken off by work in the background. A Bluetooth service that answers late no longer ends the song; headphones that are away or will not connect no longer cost the car its link; and a Bluetooth service that hangs is started again when the music stops, or after five minutes. Error reports are made, and reports and the weekly summary are sent, after the music; a report you send yourself goes at once. The check of the memory card in the background lets the music read first. When the player wakes, Wi-Fi comes back once all headphones that were connected are back, not after the first of them; at most 12 seconds later, as before. (#174)
- Wi-Fi driver: lengths of received frames and events are checked, and what does not fit is counted by reason. Reading the signal strength no longer waits 2 seconds for an answer that never comes. (#N)
- The storage of the old player is formatted only when the player knows what is on it. Before, when it could not be read in the middle of setting up Internal Storage, it counted as empty, and a file to be kept that was missing by then was lost. And the SD card lent to a computer as a drive comes back to the player only when the drive has really let go of it; otherwise both could have written to it. Both were found by tests, not on a player. (#173)
- Upstream's 1.0.0-beta.9.3.81 to 10.4.10 are in: Linux 6.18.71, newer libraries and USB program, a display that starts more reliably, Wi-Fi that switches on without breaking Bluetooth music, a charging screen without torn frames, a battery percentage that falls when charging has stopped, and logs that say more. An update whose first start shows no picture is tried once more before it goes back. The player keeps its own user without root rights, its charging limits and its way back. Upstream's apps and store stay switched off. (#172)
- Four tests of the player's session could fail on a slow computer, because the session went on before the test had looked: once the light was on again, once an app or a picture had ended. They now leave time for the look. Nothing on the player changes. (#171)
- A Bluetooth search for an app that ended could leave BlueZ saying that it still searches. The next search in Settings then found nothing, unused Bluetooth stayed on in the dark, and the Bluetooth service asked every five seconds to end it. The search now ends cleanly, and a stop that comes too late is put right at once. No image had this: it came with the search for apps, number 159. (#169)
- The Bluetooth service can tell the player how strongly each device nearby is heard, for an app that looks for something lost. Only while such a search runs, at most once a second; sound, a pairing, a connection, sleep and the end of the player's connection stop it. The usual search is as quiet as before. A Wi-Fi scan can leave out what an older scan had heard. Nothing uses either yet. (#159)
- A car or a second pair of headphones that connects by itself keeps its connection when the headphones tapped or paired last are away. Before, the player ended the car's connection again each time it came, until a restart, a tap on the car or switching Bluetooth off. A tap counts until its headphones are connected or its three tries are used up. (#168)
- An update that runs but does not pass its own check goes back without a hard reset. After three minutes the player restarts in order, at once if nothing plays and ten minutes later at most if something does. A write to the storage or the card is let finish; before, it could be cut off. A cable alone holds nothing up, and if the restart hangs the player is still reset. (#160)
- Switching off or restarting ends every program that still writes to the card or to the player's storage, right before both are unmounted, and waits less than a second for it. Before, one such program, for example an open SSH session, left the card marked as in use and the storage to be repaired at the next start. (#167)
- A resumed image build makes every changed package of ours again. Until now a changed recipe of the launcher, of Tailscale or of the platform service, or a new launcher, could stay out of the image without a word. (#163)
- The image build stops when its own build files are of another version than the image it is to make, and names both. Until now it used them without a word, so a corrected file could be left out of the build. (#162)
- With two Bluetooth devices connected, the player is told on which one a button was pressed. The player uses this to bring the sound to a car whose Next was pressed. (#166)
- One of the tests of the player's Wi-Fi requests failed now and then on a busy computer; it now waits for what it means. Nothing changes on the player. (#165)
- The built-in microphone can record: it is a sound device of its own, "Y2 Microphone". It has power only while something records, and it cannot run together with the FM radio. Apps get no access to it. Nothing uses it yet. (#161)
- An image build leaves out, by name, two more app tests that need several users, which its container does not have; they run outside it. (#164)
- A start from slow storage that goes on after the screen said "Couldn't Start (T1)" shows its progress again instead of the wrong failure. And when a first install broke off early, the screen no longer says that an update did not finish. (#157)
- When Internal Storage takes no changes at the start, for example after a filesystem error, the rest of the start still gets what it needs: Bluetooth finds its saved pairings and the player its shared folder and locks. Before, the script for `/data` stopped half way. What is saved is left as it is. (#156)
- Software updates know whose releases they are: each source has its own key, the daily check stays off until you agree to it once, and a version that lacks something your image has is only installed after a yes. Updates over Wi-Fi remain switched off, there is no release of this fork yet. (#154)
- Only the system and the player may talk to the Bluetooth service. Until now any program could, so an app could search for devices, pair or remove them without asking. In the emulator the player's own search and requests get through as before; pairing and sound still have to be tried on a Y2. (#155)
- Card check: a healthy exFAT card could be called damaged when one file's name of 15, 30 or 45 characters is the beginning of another name in the same folder. The card then stayed read-only, and Repair renamed the good file to `FILE0000000.CHK`. exfatprogs goes from 1.4.3 to 1.4.5, which compares the whole name; real faults are found and repaired as before. (#153)
- The readme says that the image is built in layers with Docker's buildx, on the building computer only. The contribution page is this fork's own: any pull request is welcome, without an issue, approval or size limit first. Issues are open, and their forms point to this fork. (#152)
- Upstream's 1.0.0-beta.9.3.74 to 9.3.81 are in: its kernel, fixes for sleep without radio firmware, and the session service that starts the player. The player keeps its own user, a service that starts again takes over the player that still runs, and the failure screen keeps its reasons. Upstream's apps, which replace the player while they run, are switched off. (#149)
- The kernel's guard of the power chip lets a driver set the parts of it that record sound. Charging, voltages and everything else stay closed as before. Nothing uses it yet. (#151)
- The player may ask the clock chip to wake it at a set time, also while its own request for sleep is running. Nothing uses it yet. (#150)
- An update, an upload or an export no longer stops because the player's storage is slow to answer once, just after much was written to it. It is asked again with more time. A check for updates is not kept waiting. (#148)
- When storage is changed or ejected, the service that is told of it is signalled so that no other program can get the signal. Before, one that had just taken over its process number could be ended by it. (#147)
- The readme is rewritten: what the system is and what this fork adds, then installing, using, each feature, and development last. It says how an image of this fork is got and updated. (#146)
- The power service is started again however often it fails, in the end once a minute. Before, five quick failures left the player without sleep and without its shutdown at a low battery until the next start. (#120)
- The image carries the Tailscale program. Nothing starts it by itself. (#126)
- An image build stops at once when an archive it needs is missing or damaged, and names it. Before, it stopped after more than an hour. (#132)
- A program that talks to the network can run as a user of its own, without rights and without a view of the music, keys and settings. Nothing uses it yet. (#123)
- A service can put the player in its owner's Tailscale network: a proxy for its programs and SSH with the owner's key. It runs only while it is switched on and Wi-Fi is up. Nothing switches it on yet. (#124)
- `y2-platform tailnet` switches the Tailscale service on, also for a set time, and off, and gives the address for the login. It is off until asked for. (#125)
- The player's own pages may ask for the Tailscale service, and a sign-in that takes long holds up nothing else. (#128)
- A full reset also removes apps that an app launcher keeps in a folder of its own. (#127)
- The player trusts updates signed with this fork's own key, and with that key only newer ones. Updates are still switched off. (#122)
- Building an image no longer compiles every third-party package again because of a comment in the configuration. (#129)
- The other projects' packages of an image are built in five layers, so a new or changed one no longer builds all of them again. (#131)
- When music transfer gives up after five failures while the SD card is being lent to a computer, the player gets the card back at once. Before, it could not use the card until the cable was pulled. A card the computer still has is never taken from it. (#130)
- Every image package holds the recovery image, so an update can be made from any image. Before, only the public package had it. (#133)
- Each image can have an update number of its own (`build.py --image-number`), so the player takes it as newer than the image before. (#134)
- `tools/update/over_ssh.py` asks a player over SSH which image runs, and whether it would take a finished image as an update. (#135)
- One command on the computer with the signing key installs a finished image on a player over SSH and says which image runs afterwards. If the new image does not confirm itself, the old one comes back. (#136)
- A new version whose start stands still, or that never confirms itself, goes back to the previous one by itself. Before, somebody had to press Power. (#138)
- A test of the RTC alarm no longer hangs now and then, which would have stopped an image build. (#140)
- The image build runs its test programs beside each other, so that the tests take less of its time. The same tests run, and one that fails still stops the build. (#141)
- The image build has a step of its own for Tailscale and one for the fonts. A change of the updater or of the small tools builds neither again. (#142)
- `tools/update/over_ssh.py` reports a finished update also when the player has no Internal Storage, and waits up to 40 minutes for a player that goes back. (#137)
- The player no longer accepts updates signed with upstream's development key, which could also install older versions. (#139)
- An update that hangs is tried three times. Then the player says so, and turns off if nobody presses Power or connects a computer. Before, it restarted until the battery was empty. (#144)
- `tools/update/over_ssh.py` no longer lends the player the SSH keys of the computer it runs on, whatever the owner's ssh settings say. Host names, jump commands and ports from those settings go on working. (#143)
- The readme says that this is a fork and shows in one picture what both have and what only one of them has. (#145)

## Image T, 28 December 2026

**On a Y2:** not installed yet.

- The licence of the Mosaic skin's font is listed with the others. (#117)
- After a failed start the player powers off after ten minutes on battery, also when a cable was in before or the first try to power off failed. Before, it could stay awake and dark until the battery was empty. The recovery's search for storage ends after 40 seconds instead of several minutes. (#119)
- A copy over USB that was cut off when its program died no longer leaves a hidden file behind that keeps its space and its folder from being deleted. (#118)

## Image S, 27 December 2026

**On a Y2:** not installed yet.

- With the music sync program in the image, a start makes the folder for its pairing. One that is there stays as it is. (#115)

## Image R, 27 December 2026

**On a Y2:** not installed yet.

- The image build runs its tests at normal priority, so that a busy computer does not fail them. It still compiles at low priority. (#116)
- An SD card or internal storage that is busy writing is no longer reported as failed because it answers late. (#114)
- Upstream's 1.0.0-beta.9.3.72 and 9.3.73 are in: fixes for sleep, power off and storage, codes on the "Couldn't Start" screen, build packages in releases. The code stands beside the title, so that the whole reason still fits. (#110)
- A second run of the Buildroot edits changes nothing. (#112)
- A stuck screen program no longer holds the player back at the start. (#109)
- CI tests the two halves of a change in both repositories together. (#111)

## Image O, 27 December 2026

**On a Y2:** installed; no results yet.

- Bluetooth music that is more than a second late is dropped, and the log says how much. (#108)
- A fresh install ends an update that was stuck. (#107)

## Image N, 27 December 2026

Emulator only.

- Wi-Fi stays off the antenna while music plays over Bluetooth and its network is out of reach. (#106)
- The image build makes the kernel in two layers. (#105)

## Image L, 27 December 2026

Emulator only.

- Updates can come from one of several named sources, and the player may choose. No image names more than one yet. (#99, #100)
- A stop of the player waits for no pause and leaves nothing running. (#101)
- Image build: checks run beside the build (#102), a changed source file is never taken for the old one (#103), one command fetches all it reads (#104).

## Image K, 27 December 2026

**On a Y2:** a night asleep took the battery from 99 % to 92 %. Music over Bluetooth stuttered badly in a car; the cause is not known yet.

- Bluetooth headphones that answer slowly connect at once. Before, it could take up to a minute. (#97)
- A start that finds no storage says which check failed, and the search ends by the clock. (#93, #98)
- A lost stop signal does not hold the player up on the failure screen. (#89)
- A power test image: sleep, measure, restart, report. (#88)
- Releases are built without a key and signed apart, and never published without a named repository. (#91, #87)
- Image build: it runs the tests (#83), a failed group hides no other (#82), twelve jobs and nothing built twice (#96), a weekly run of its checks (#92).
- Tests: faster platform checks (#86), a steady clock and counted cases (#90), steadier tests (#85, #94, #95), GitHub actions pinned by commit (#84).

## Image J, 27 December 2026

Emulator only, but for the first two: they were tried **on a Y2** with image I, before they were merged, and worked.

- The front buttons raise interrupts instead of being asked 50 times a second. (#28)
- A charger plugged in while the battery is almost full starts in the last stage of charging, without an error. (#22)
- SD cards are safer: not mounted while a check still works on them (#76), back after a killed repair, grow or format (#78), away until the player has noticed a repair (#71), and a repair has the time it needs and ends with its command (#77, #80).
- ext4 cards belong to the player. (#69)
- A card put in later gets the crash report. (#72)
- The boot record names the start scripts that failed. (#73)
- The image is built with BuildKit. (#81)
- Tests: GitHub runs the script tests in BusyBox (#75) and those that need root, a card, the fonts or a QR reader (#68, #70); the platform gate goes by exit status (#67). A package's source notice names its repository (#74, #79).

## Image I, 26 December 2026

The player no longer runs as root. **On a Y2:** buttons, sleep and charging near full worked.

- The player gives up root, FM radio and file sharing included. (#66, #62)
- The owner's copy of the firmware is opened once and through no link. (#63)
- A broken folder of the player shows the failure screen. (#64)
- Every number in a firmware image has a limit. (#65)

## Image H, 26 December 2026

**On a Y2:** start, playback, Wi-Fi, Bluetooth, sleep and waking, SD card, USB copy and FM radio worked.

The way to a player without root

- The player has its own user and groups, and a command starts it that way. (#32, #57)
- What it may ask the platform for stands in a fixed list, Wi-Fi commands too. (#35, #50, #59)
- Its devices, state files, sleep locks, power off and the radio service are open to its group. (#33, #36, #37, #40, #43, #44, #47)
- Its files, memory cards and new files on internal storage belong to it, also those that come over SFTP. (#42, #45, #49, #51, #60, #61)
- Root reads the player's files without following links, and the start script's files are where only root can write. (#58, #46)
- Copies in memory of what lies in closed folders, the boot record included. (#55, #56)
- A damaged cover picture does not stop the change of owner. (#48)

The rest

- Power: a state file is written only when it changes, and shutdown and USB are states to wait for. (#24, #25)
- The failure screen says why the player did not start, also when the storage takes no file. (#27, #52)
- The boot screen hands the display to the player, never loses a stop signal and never waits for a writer. (#30, #31, #38)
- Boot and charging screens use Reborn's current layouts. (#29)
- The state folder exists before the player starts. (#26)
- Room for the app launcher's service. (#41)
- Old boot records go in the order of their names (#53); tests and checks (#34, #39, #54).

## Image G, 25 December 2026

Emulator only.

- A sleep whose settle count reads out of range is put off, not counted as failed. (#12)
- The player starts before the radios. (#14)
- The rescue screen shows why the start failed, turns off after ten minutes on battery, and comes when the kernel modules cannot be copied. (#16, #15, #20)
- An empty or cut Wi-Fi settings file is repaired at the start. (#17)
- Apps without root can look up host names. Seen working **on a Y2** with image H. (#23)
- A settings reset takes the copies of the player's session too. (#19)
- This fork ships no upstream release channel, so Software Update installs nothing from there. (#18)
- Builds and tests: pinned Alpine tools (#13), the boot screen's milestone check (#21).

## Image F, 24 December 2026

The first image with this fork's changes. **On a Y2:** it started and played; apps without root could not look up host names.

- One failed sleep no longer blocks sleep until the next update: it is tried again after 1 and 4 hours, and each decision is noted. (#10)
- Setup, format, grow and repair never erase what could not be read. One bad voltage reading no longer upsets the battery percentage. (#6)
- Error reports keep out names, addresses and keys that got through before. Uploads and USB recover after a fault. (#7)
- Wi-Fi and Bluetooth recover from lost networks, players and pairings. (#8)
- The watcher of the Bluetooth encoder's rate sleeps between its samples. (#5)
- Less work while no owner key is installed: the SSH check waits five seconds. (#4)
- Tests and tools: every test module runs, and CI checks the list (#1, #11), a fork's change is tested with the fork's other repository (#9), the power comparison takes an unreadable sensor (#3), more time for the handover test (#2).
