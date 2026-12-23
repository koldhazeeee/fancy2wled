# Firmware updates over Wi-Fi

After the first USB install you update the board from its setup page, without a cable. It is **off until you set an update password and switch updates on**.

## Update from the internet (from 0.7.0)

1. Setup page, **Device** tab, *Firmware updates*: set an update password and allow updates, as for an upload (below).
2. Press **Check for updates**. If there is a newer release, its version is shown.
3. Enter the update password and press **Update to ...**. The board downloads the file, installs it and restarts.

**Check by itself every 12 hours** is off unless you tick it. It waits while the lights are following the picture, and only tells you: nothing is ever
installed without you.

The board asks GitHub (`github.com` and the addresses it sends downloads to) over HTTPS, and GitHub sees your public IP address, as for any visit.
**Nothing is fetched unless you press the button or tick the box.** For a board you keep off the internet, upload the file by hand.

## Upload a file

1. Download `fancy2wled-atoms3-<version>.bin` from the project's GitHub *Releases* page. **Not** the `-install.bin` file: that one is for a new board over USB,
   and the setup page refuses it. `SHA256SUMS.txt` has the checksums.
2. Setup page, **Device** tab, *Firmware updates*.
3. First time only: **set a password** (8 to 64 characters), then tick **Allow firmware updates over Wi-Fi**. The tick box is locked until a password exists.
4. Choose the file, enter the update password, press **Update firmware**. A progress bar shows the upload, then the page waits for the board to come back and
   shows the new version.

Your settings, calibrated layouts and MQTT login are kept. Updating from 0.5.4 or earlier (the C++ firmware) works the same way, and uploading the 0.5.4 file
takes you back. PlatformIO's over-the-air upload is not supported from 0.6.0.

To change the password later you need the current one. A config file you import can never set it (and exports leave it out).

**Forgot the password?** Switching updates off needs no password, but changing the password does. To start over, hold the board's button for 8 seconds (a factory
reset: it clears the Wi-Fi and every setting, the update password included).

## How a release from the internet is checked

Each release carries `update.json` (version, size and SHA-256 of the update file) and `update.json.sig`, its Ed25519 signature. The private key is kept by
the maintainer, not on GitHub; the public half is built into the firmware. The board installs only if the signature is that key's, the version is newer
than its own, and what it downloads has exactly that size and SHA-256. So a damaged download is refused, and so is a file put into a release by someone
who got into the GitHub account. Before signing, the tool also checks that every file in the draft is the one the release workflow built from the commit
the maintainer's own tag names, so a file swapped before signing is refused too. It cannot protect against a change to the source that was committed and
tagged, or a compromised build tool: the versions of those are fixed in `.github/workflows/ci.yml`.

## A new board, or one that no longer starts

Over USB, with [espflash](https://github.com/esp-rs/espflash/releases):

```
espflash write-bin 0x0 fancy2wled-atoms3-<version>-install.bin
```

**This erases every setting.** Export your config from the setup page first if the board still answers.

## What protects the board

* Nothing is accepted while updates are off, or without the password. 5 wrong passwords in a row lock every password check for a minute.
* The password travels unencrypted, like the rest of the setup page (it is plain HTTP on your network). Use one you do not use anywhere else. Anyone who can
  reach the board **and** knows the password can replace the firmware.
* The upload is a raw body with the password in a header (`X-Update-Password`). A page on another web site cannot make your browser send that header, so
  visiting a bad page cannot start an update.
* Before anything is written the file must look like an ESP32-S3 application image (header, chip id, app descriptor), fit the slot, and contain this
  project's marker text: a bootloader, partition table, text file or another project's firmware is refused with a message, and nothing changes.
* The image is written into the slot that is **not** running and only chosen for the next boot when the whole file has arrived and passed the ESP-IDF
  integrity check. A cut connection or a truncated file changes nothing.

## If the new firmware does not work

A new firmware starts as *pending*. The board keeps it (*valid*) once it has been **on your network for 45 seconds**. If it crashes or restarts before that, the
bootloader goes back to the previous firmware by itself and the setup page says *The last update did not start properly...* A firmware that cannot join your
Wi-Fi is not kept either: unplug the board and plug it in again, and the previous one comes back.

Because the bootloader can only go back to a firmware that was confirmed, **a new update is refused while the running one is still pending** (about the first
minute after an update: the page says how many seconds). Without that rule a second update during that minute would leave nothing to go back to.

If a firmware is confirmed and still misbehaves, upload an earlier release's file, or install over USB.

## Details

* While an update is written the lights are handed back, nothing is streamed and the board's LED is magenta; Home Assistant's *State* shows
  *updating firmware*. The board restarts by itself afterwards.
* `GET /api/update` returns `{supported, auto, current, available, state, done, size, checkedAgoS, error}`; `POST /api/update/check` and
  `POST /api/update/install` (`{"password": ...}`) start the work, which the board does on its own.
* `GET /api/ota` returns `{enabled, passSet, version, slot, imageState, maxBytes, rolledBack, busy}` (no secrets). `POST /api/ota` is the upload.
* The check of the file is in `crates/fwb-core/src/image.rs`.
* The slots are `app0` and `app1`, 3264 KB each ([firmware/partitions.csv](../firmware/partitions.csv)); the firmware is about 1.9 MB.
