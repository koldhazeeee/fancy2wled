# Compatibility contract: C++ <-> Rust

What the Rust firmware must keep, so that a board can be updated over Wi-Fi, keep its settings, and be taken back. The C++
sources it names (`src/`, `include/`) were removed for 0.6.0: see the `v0.5.4` tag.

## Flash layout

The installed bootloader and partition table are not replaced by a Wi-Fi update. The table is Arduino's `default_8MB.csv`:

| name | offset | size |
|---|---|---|
| nvs (settings) | 0x9000 | 0x5000 |
| otadata | 0xe000 | 0x2000 |
| app0 | 0x10000 | 0x330000 |
| app1 | 0x340000 | 0x330000 |
| spiffs (unused) | 0x670000 | 0x180000 |
| coredump | 0x7F0000 | 0x10000 |

## Update images

The C++ firmware only accepts an upload that:

- starts with byte `0xE9` and carries chip id 9 (ESP32-S3) at offset 12;
- has the application descriptor magic `0xABCD5432` at offset 32;
- contains the text `FANCY2WLED-IMAGE-MARK-1` anywhere;
- is at most 0x330000 bytes.

The Rust image must meet all four, and apply the same checks to what is uploaded to it.

The installed bootloader has **rollback** switched on: a new image stays *pending* until the application confirms it, and
a restart before that brings the old firmware back. The Rust firmware confirms itself after 45 s of running, and refuses
another update until then.

## Settings in flash (NVS)

Namespace `fwb`. Types as Arduino's `Preferences` wrote them: **i32** = `int`, **u8** = `bool`, **str** = string,
**f32** = a 4-byte little-endian **blob** (not an NVS number).

| keys | type |
|---|---|
| `nT` | i32 |
| `kBri` `kGam` `kSat` `kSmo` `kBoost` `kDead` | f32 |
| `kMot` `kAdp` `kFade` `kFlash` `kBcut` `kBsp` `kLvl` `kTmp` `kVib` `kOut` `fps` | i32 |
| `kSnap` `kPred` `kDith` `enabled` | u8 |
| `tvMode` `tvSecs` | i32 |
| `mqOn` `perf` `otaOn` `boxMir` | u8 |
| `mqPort` `mqAmb` `boxLay` | i32 |
| `mqHost` `mqUser` `mqPass` `mqBase` `mqDisc` `otaPass` `pgPass` `boxHost` `ssid` `pass` | str |

Per target. Target 0 uses the bare name; targets 1 to 3 append the number (`wHost`, `wHost1`, ...).

| keys | type |
|---|---|
| `tName` `wHost` | str |
| `tKind` `lSharp` `tBlur` `wStart` `wCount` `wBri` `lType` `lEdge` `lSf` `lSl` `lCorner` `lS0` `lS1` `lS2` `lS3` `lShift` `lSgl` `lSgz` | i32 |
| `tOn` `lVivid` `tDark` `wOn` `wRestore` `whiteMin` `lRight` `lCcw` `tLin` | u8 |
| `tSat` `tTrim` `tWr` `tWg` `tWb` | f32 |
| `tbl4` (calibrated layout, 4 bytes per LED: zone a, zone b, blend, distance) | blob |

Defaults and clamping are those of `loadTarget()` / `loadFromFlash()` in `src/settings.cpp`. A missing key means the
default. Writing uses the same types, so the C++ firmware can read what the Rust one saved.

Namespace `fwbgv` (a Govee light's state from before the stream, kept across restarts), per target number `t`:
`h<t>` str (address), `o<t>` i32 (on), `b<t>` i32 (brightness), `c<t>` i32 (`r << 16 | g << 8 | b`).

Namespace `fwb_tls` (the phone calibration's certificate) is left alone, and erased by a factory reset.

## Network

- Name `fancy2wled.local`; mDNS services `_http._tcp` 80 and `_fancy2wled._tcp` 80 with TXT `id` and `ver`.
- Setup access point `Fancy2WLED-Setup`, address 192.168.5.5, open, with a captive portal.
- Device id: the 12 hex digits of the efuse MAC, as `deviceId()` formats them. Home Assistant entities hang off it.
- UDP 19875 in (Sync Box), UDP 4048 out (DDP), Govee LAN API on 4001 / 4002 / 4003.

## Web API

Same paths, methods, JSON fields, status codes and error texts as `src/webserver.cpp`, except the removed phone
calibration routes (see [PLAN.md](PLAN.md)). `/api/status` keeps `https` and `features.phoneCal`, both `false`.
POSTs must be `application/json`. The page password travels in `X-Fwb-Password` or in the body's `auth`.

The export file stays `"format": "fancy2wled-config"`, version 2; versions 1 and 2 import, with their tables.

Numbers are printed as the C++ firmware printed them: at most seven significant digits, whole numbers without a
fraction.

## Deliberate differences

- A save made while a live preview is on writes only what the save asks for; the rest stays a preview. The C++
  firmware saved the whole preview with it.
- Two messages no longer mention the phone calibration: `There is no calibrated layout for this target.` and
  `The calibrated layout is for N LEDs. Change the count back.`
- A Govee light's state from before the stream is recorded before the light is switched on, not after, so a restart at
  any moment keeps it.
- A Govee light that is switched on for a stream is asked, a few times just after the start, whether it is on, and sent
  the request again while it says it is not. The C++ firmware sent it once and left the light dark if that was lost.
- Markers on a switched-off target prepare it once, not on every pass of the relay loop.
- The LED finder lets a stream that is starting or stopping on the WLED finish, and holds a new one back, while it
  reads what to hand back.
- The setup page does not offer the camera calibration.
- The per-LED colour work is in whole numbers, so a channel can differ from the C++ firmware's by one level.
- Another site's page cannot use the relay through a browser. A change must be sent as `application/json` (not merely
  containing it); a request that names the page it comes from (`Origin`) must name the relay itself; and `/api/` is
  answered only when the relay is reached by an IP address, a name without a dot, or a home network's name (`.local`,
  `.lan`, `.home`, `.home.arpa`, `.internal`, `.localdomain`, `.fritz.box`, `.attlocal.net`,
  `.mynetworksettings.com`, `.speedport.ip`). Anything else gets 403, and the setup page says why.
- The searches and the questions to devices (`/api/wifi/scan`, `/api/wled/discover`, `/api/wled/info`,
  `/api/govee/discover`, `/api/govee/info`) need the header `X-Fwb-Page`, which the setup page sends: a browser gives no
  `Origin` with a plain request, so another site could otherwise set them off. A script that calls them must send it too.
- JSON from the network is limited in nesting and size, and a WLED's reply to 24 KB: the board would restart otherwise.
- After the hand-back before a restart nothing is started again.
- While the board is off the network the relay leaves the lights as they are, and it rejoins at once.
- No PlatformIO over-the-air upload (`espota`, `pio run -e atoms3-ota`): PlatformIO does not build the Rust firmware.
  Updates go through the setup page.

## Home Assistant

Same base topic (`fancy2wled/<last 4 of the id, lower case>` unless set), state JSON, command topics, discovery topics and
`unique_id`s as `src/mqtt_ha.cpp`, so entities, names and automations survive the update.
