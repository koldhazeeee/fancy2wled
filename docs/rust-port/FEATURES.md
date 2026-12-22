# Feature checklist and end-to-end coverage

The end-to-end test (`crates/fwb-e2e`, stage 2) treats the relay as a black box. It plays the Sync Box, stands in for
WLEDs, a Govee light and an MQTT broker, drives the web API, and checks what comes out. It runs against the C++ firmware
on the board, the Rust build on a PC, and the Rust firmware on the board. It saves the board's settings first and puts
them back afterwards.

## Running it

The board and this computer must be on the same network, and the computer must let the board reach it (ports 80, 1883,
4001, 4003 and 4048; on Windows choose *Allow* when asked). The test takes over the board for about eight minutes: the
lights stop following the TV, Home Assistant loses the board for part of it, and it restarts once.

```text
cargo run -p fwb-e2e -- <board address>              # everything
cargo run -p fwb-e2e -- <board address> --no-flash   # only what writes nothing to the board's flash
cargo run -p fwb-e2e -- <board address> restore      # put the settings back after an interrupted run
cargo run -p fwb-e2e -- <board address> measure      # speed and memory while streaming, instead of the test
cargo run -p fwb-host                                # the Rust relay and web API on this PC, then:
cargo run -p fwb-e2e -- 127.0.0.1:8080               # everything
```

`--record` saves the exact LED data of the still-picture tests to `crates/fwb-e2e/snapshots/output.json`; record it
with the C++ firmware only, as that file is what the Rust firmware is compared with. A copy of the settings from before
the run is kept in `target/e2e/`.

`auto` = checked by the test. `hand` = needs a person (a button, an LED, an access point), with written steps.

| # | feature | checked by | C++ | Rust |
|---|---|---|---|---|
| **Sync Box input** | | | | |
| 1 | Decode both boxes' frames, all key sizes | auto | pass | pass |
| 2 | Ignore damaged and foreign datagrams; count them; diagnostics file | auto | pass | pass |
| 3 | Only accept one box address; report others | auto | pass | pass |
| 4 | Mirror left and right | auto | pass | pass |
| 5 | Box zones: first and newer box | auto | pass | pass |
| 6 | Box speed detection; scene cuts; arrival statistics | auto | pass | pass |
| **WLED output** | | | | |
| 7 | DDP RGB and RGBW, offsets, chunking, push flag, sequence | auto | pass | pass |
| 8 | Keep-alive for a still picture; nothing when unchanged | auto | pass | pass |
| 9 | Turn on and set brightness at start; hand back at stop | auto | pass | pass |
| 10 | Two targets on one WLED hand back once | auto | pass | pass |
| 11 | Up to four targets, 2000 LEDs; add and remove | auto | pass | pass |
| 12 | Names resolved, and followed when the address changes | hand | by hand, not done | names work; by hand, not done |
| **Layouts** | | | | |
| 13 | Straight run: side, direction, TV part | auto | pass | pass |
| 14 | Loop: corner, direction, sides, shift | auto | pass | pass |
| 15 | Single colour: four modes, five zone sets | auto | pass | pass |
| 16 | Stored calibrated table | auto | pass | pass |
| 17 | Smooth beyond the TV; zone edge sharpness; picture map and usage | auto | pass | pass |
| **Look** | | | | |
| 18 | Brightness, gamma, saturation, temperature, vibrance, box levels | auto | pass | pass |
| 19 | Per target: brightness, saturation, white balance, vivid, linear light, blur, dark outside | auto | pass | pass |
| 20 | Smoothing over time; Reaction boost; output rate | auto | pass | pass |
| 21 | Motion smoothing; adaptive smoothing; Predict between packets; snap on cuts | auto | pass | pass |
| 22 | Black cut-off, hold steady, dither, limit flashes, fade in and out | auto | pass | pass |
| **Behaviour** | | | | |
| 23 | TV off: do nothing, hand back, switch off | auto | pass | pass |
| 24 | Box silent: hand back; pause and resume | auto | pass | pass |
| 25 | Test pattern, markers, light a zone, LED finder | auto | pass | pass |
| 26 | Lights handed back before a restart or update | auto | pass | pass |
| **Govee** | | | | |
| 27 | Discover and check a light | auto | pass | pass |
| 28 | Stream per segment, rate limit, restore state, restore after restart | auto | pass | pass |
| **Web** | | | | |
| 29 | Setup page and stylesheet, compression, ETag, 304 | auto | pass | pass |
| 30 | Status, Home Assistant summary, zones, live lights | auto | pass | pass |
| 31 | Settings: save, live preview, revert, validation errors | auto | pass | pass |
| 32 | Export (with and without secrets) and import versions 1 and 2 | auto | pass | pass |
| 33 | Page password, lockout, JSON-only POSTs | auto | pass | pass |
| 34 | WLED discovery and check | auto | pass | pass |
| **Home Assistant** | | | | |
| 35 | Discovery, state, availability, every command topic | auto | pass | pass |
| 36 | Ambient colour; performance statistics | auto | pass | pass |
| **Board** | | | | |
| 37 | Setup access point, captive portal, Wi-Fi scan and save | hand | scan passes; setup by hand, not done | scan passes; setup by hand, not done |
| 38 | Status LED colours; button tap and factory reset | hand | by hand, not done | by hand, not done |
| 39 | Update over Wi-Fi: password, lockout, bad files, rollback | auto + hand | automatic part passes | automatic part passes; rollback seen |
| 40 | Reboot, factory reset, reset reason | auto + hand | automatic part passes | restart passes |
| **Upgrade** | | | | |
| 41 | C++ -> Rust over Wi-Fi keeps every setting | hand (needs the update password) | pass | over USB pass; by hand not done |
| 42 | Rust -> C++ keeps every setting | hand (needs the update password) | pass | by hand, not done |

The C++ column is from firmware 0.5.4 on the board. Every section of the test has passed, though not all in one single
run: mistakes in the test itself were fixed and the affected sections run again. The Rust column is from the Rust
firmware on the board, where the whole test passes in one run (on a PC too).

## Checks by hand

- **12**: give the WLED a new address (router) and see that the lights come back within a minute.
- **37**: factory reset, join `Fancy2WLED-Setup`, see the setup page appear by itself, pick the network, save.
- **38**: status LED colour while relaying, paused and waiting; tap the button (pause and resume); hold 8 s (reset).
- **39**: upload a real image through the setup page; upload a file that is not firmware.
- **40**: factory reset from the setup page.
- **41**, **42**: upload the Rust image from the C++ setup page, wait a minute, upload the C++ image from the Rust page;
  compare the settings and the export with those from before.

RGBW output (part of 7) cannot be switched on through the web API, so it is checked by the core tests only. Rows 41 and
42 were tried over Wi-Fi with the first Rust firmware (stage 3), which had no lights yet; repeat them with each release.
