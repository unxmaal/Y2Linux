# Contributing to Y2Linux and Y2Reborn

This fork is for rapid development. New features, experiments, fixes and documentation are all welcome, at any size and
at any time. It takes in upstream's changes regularly, and some of its own may be offered to upstream later.

These rules apply to both repositories.

## Report a fault or ask for a feature

Open an [issue in Y2Linux](https://github.com/unxmaal/Y2Linux/issues) or in
[Y2Reborn](https://github.com/unxmaal/Y2Reborn/issues). Either is fine. For a fault, the version shown under
About on the player and an [error report](docs/ERROR-REPORTS.md) help most.

## Send a change

Open a pull request against `main`. No issue, approval or prior discussion is needed. Open it as a draft to show
unfinished work or to ask about an idea.

- **Describe it.** Say what changed, why, and how it was tested.
- **Say whether it ran on a Y2.** A Y2 is not required. For sound, power, radio and storage, tests on a computer do not
  show how the player behaves, so the description must say which of the two it was.
- **Pass the checks.** GitHub runs formatting, clippy, the tests and the platform gate. `tools/development/platform-gate.sh`
  runs the gate on a computer and prints `GATE OK`.
- **Link the other half.** A change to both repositories is two pull requests. Put `Pair: NUMBER` on a line of its own in
  each description, with the number of the other one; GitHub then tests them together.

The [coding standard](docs/CODING-STANDARD.md) describes how the code is written. AI tools may be used; name them in the
description.

## What cannot be merged

- **Changes that make charging or the battery unsafe.** The charge current and voltage limits and the low-battery
  shutdown stay as they are.
- **Files that may not be passed on**, such as MediaTek's radio firmware or parts of the stock system.
- **Keys, passwords and personal data.**

Contributions are published under the licence of the files they change.

## Changes meant for upstream

[SchulzCode/Y2Linux](https://github.com/SchulzCode/Y2Linux) and
[SchulzCode/Y2Reborn](https://github.com/SchulzCode/Y2Reborn) are separate projects with
[rules of their own](https://github.com/SchulzCode/Y2Linux/blob/main/CONTRIBUTING.md), among them an approved issue and a
size limit. A pull request here is not passed on to them automatically.
