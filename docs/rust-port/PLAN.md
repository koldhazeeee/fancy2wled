# Rust port: plan

The firmware was rewritten in Rust on the `rust` branch. The C++ firmware stayed in the tree, as the reference, until the
Rust one passed the same end-to-end test on the same board; it was removed for 0.6.0 and is at the `v0.5.4` tag.

## Goals

1. Every feature of 0.5.4, **except the phone-camera calibration**, which is removed.
2. A board running the C++ firmware updates to the Rust one from the setup page (*Firmware updates*) and keeps every
   setting, and can be taken back the same way. See [COMPATIBILITY.md](COMPATIBILITY.md).
3. Strict Rust.
4. Measurably faster and leaner than the C++ firmware.

## Decisions

**Framework: `esp-idf-svc` (Rust `std` on top of ESP-IDF).** It reads the flash settings the C++ firmware wrote, and uses
the same firmware-update and rollback machinery as the installed bootloader, plus ESP-IDF's Wi-Fi, mDNS, MQTT and HTTP.
The alternative, `esp-hal` (no operating system), is the one Espressif itself maintains, but each of those would have to be
rebuilt, and reading the old settings would be the biggest risk. `fwb-core` is `no_std`, so it could move later.

**Versions** (newest stable releases when the port started; pinned, and raised on purpose):

| what | version |
|---|---|
| Rust, host crates | 1.100.1 |
| Rust, ESP32-S3 (Espressif's Xtensa fork) | 1.100.0.0 |
| `esp-idf-svc` / `esp-idf-hal` / `esp-idf-sys` | 0.54.2 / 0.48.0 / 0.39.0 |
| ESP-IDF | 6.1.1 |
| `mdns` component | 1.16.1 |
| `mqtt` component | 1.1.0, held: 1.2.0 sends an event that `esp-idf-svc` 0.54.2 panics on |
| `libm` | 0.2.16 |
| `flate2` (build only: compresses the page) | 1.1.11 |
| `libc` (firmware only) | 0.2.191, held: `esp-idf-sys` 0.39.0 does not build with 0.2.192 |
| `espup` / `espflash` | 0.19.0 / 4.7.0 |

**Layout**

| path | holds |
|---|---|
| `crates/fwb-core` | pure logic: frames, layouts, colour, timing, packets. `no_std`, no I/O, no allocation |
| `crates/fwb-app` | settings, web API, relay state machine, MQTT; talks to the platform through traits |
| `crates/fwb-host` | runs `fwb-app` on a PC, for tests without a board |
| `crates/fwb-e2e` | the black-box end-to-end test |
| `firmware/` | ESP32-S3 glue: Wi-Fi, flash settings, sockets, web server, LED, button, updates |

**Strictness.** `unsafe` is forbidden in every crate under `crates/`. Clippy's `pedantic` set is an error. `unwrap`,
`expect`, `panic!` and slice indexing are errors outside tests, because a panic restarts the board. An exception needs
`#[expect(..., reason = "...")]`. In `firmware/`, `unsafe` is only for an ESP-IDF call with no safe wrapper, each with a
`// SAFETY:` comment.

**Commits.** One per step on `rust`, and only with `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test` green.

## Stage 3 results

The first Rust firmware (`firmware/`), written into the spare slot over USB as an update would leave it, on the board's
own C++-era bootloader (ESP-IDF 4.4):

- boots; reads 178 stored settings, none with the wrong type (the 3 absent are calibration tables never made);
- joins Wi-Fi with the same address and device id, serving in 6 s, confirmed at 45 s;
- a restart before it confirmed itself brought the C++ firmware back by itself;
- wrote nothing to the settings area: every entry in it was byte-for-byte the same afterwards.

Then through the setup page, as a user would do it: the Rust image uploaded from the C++ firmware, and the C++ image
uploaded back from the Rust one. The settings and the stored calibration afterwards were the same as before.

Two compatibility rules it has to keep: the image header says DIO, 80 MHz, 8 MB (the bootloader takes these from the
application), and `EspDefaultNvsPartition::take_with(false)`, never `take()`, which erases every setting if it decides
the partition is full or newer.

## Stage 4 results

`fwb-core` holds everything from a Sync Box datagram to the bytes of a WLED or Govee frame: every kind of golden vector
passes (a test fails if a new kind appears without one), and the whole per-strip output chain gives the same bytes as the
C++ core on 480 recorded ticks (`test/golden_tick.txt`, made by `tools/gen_tick_vectors.cpp`). The maths is still in
floating point, as in C++: speed is stage 9's job, measured on the board.

## Stage 5 results

`fwb-app` holds the settings, their checks and the web API's settings routes; `fwb-host` serves it on a PC:

```text
cargo run -p fwb-host
cargo run -p fwb-e2e -- 127.0.0.1:8080 --no-lights --only config --only persist
```

All 80 checks of those two sections pass. A real board's stored settings (179 keys, none of an unexpected type), loaded
into the PC server, give the same configuration as the C++ firmware gave for that board (291 values) and the same export
apart from the firmware version. The firmware does not use `fwb-app` yet: that is stage 8.

## Stage 6 results

The relay is in `fwb-app` (`src/relay/`): box input, the output step, fades, TV off, the WLED and Govee jobs, the LED
finder, markers, zone light, test pattern, hand-back before a restart, and the routes the setup page uses for them. It
reaches the network through two small traits (`net.rs`), one that never blocks for the relay loop and one for the
background jobs. `fwb-host` runs it with a receiver, a relay and a job thread.

```text
cargo run -p fwb-host
cargo run -p fwb-e2e -- 127.0.0.1:8080 --only config --only output --only snapshots --only temporal ^
    --only lifecycle --only govee --only persist --only reboot
```

245 checks pass, none fail, 31 of the 42 features. The 64 still pictures match the frames recorded from the C++
firmware to within one level. Left for later: the setup page, Home Assistant and WLED discovery (stage 7), the board's
own features (stage 8). On one computer the box cannot be locked to its (loopback) address, so that one check stays a
board check; a unit test covers it.

Changes to the test, all for a relay that answers within a millisecond: the start-up check leaves the lights parked,
and "streams the picture" waits for the new colour (both relays first send the picture they still hold).

## Stage 7 results

The setup page (the C++ one without the phone calibration), the rest of the web API, firmware upload rules, Home
Assistant over MQTT and the performance statistics are in `fwb-app`. The page is compressed into the program by the
crate's build script. `fwb-host` adds a small MQTT client, serves the page and takes uploads (checked, then thrown away).

```text
cargo run -p fwb-host
cargo run -p fwb-e2e -- 127.0.0.1:8080
```

The whole end-to-end test passes on the PC: 384 checks, 38 of the 42 features, twice in a row. Left are those that need
hands or a board (12, 38, 41, 42). Unit tests cover what a PC run cannot: an upload that goes through, the setup access
point's Wi-Fi form and captive portal, and *Check this WLED*.

What stage 8 has to provide on the board, all behind traits: sockets and the HTTP client, the WLED search (mDNS), the
Wi-Fi scan, ESP-IDF's MQTT client, the firmware slots, the settings and Govee stores, and the facts and measurements in
the status.

## Stage 8 results

`firmware/` now drives the board for `fwb-app`: Wi-Fi with the setup access point and captive portal, the sockets, web
server and WLED search, MQTT, the firmware slots with rollback, the light, the button and the measurements.

On the board, written into the spare slot over USB as an update would leave it:

- every setting is as the C++ firmware gave it (configuration and export the same apart from the firmware version);
- the whole end-to-end test passes in one run: 386 checks, 38 of the 42 features (the other four need hands);
- it finds the WLEDs by mDNS and scans Wi-Fi;
- twice while being brought up a new image crashed at start, and the installed bootloader brought the old one back.

The image is 1.9 MB of a 3.3 MB slot (C++: 1.2 MB). Memory, in KB of 1000 bytes:

| | C++ 0.5.4 | Rust |
|---|---|---|
| free while streaming | about 170 KB | about 148 KB |
| lowest since boot, normal running | 133 KB (one reading) | 97 KB |
| lowest during the whole end-to-end test | not measured | 59 KB |

So **the Rust firmware uses more memory than the C++ one**, against the target of not less free: a task for stage 9.

What a board needed that the PC did not show:

- The relay's large parts live on the heap: on the main task's stack they overflowed it at start.
- Rust restarts when an allocation fails, and an import ran out: large replies are streamed, JSON values are moved
  rather than copied, and Home Assistant announcements are made and sent a few at a time.
- ESP-IDF's MQTT client looks at its queue once a second unless told otherwise (now 50 ms).
- The finder holds a new stream back while it reads a real WLED, which takes long enough for a stream to start.

Changes to the test, for real lights and a real network: the packet check parks the targets instead of reverting the
preview (a real Govee light is slow to hand back, which delayed the next check); the output-rate limits allow a frame on
every tick plus one for every box frame, which is what both firmwares do; announcements are waited for by name.

Not tried by hand yet: the setup access point, the light's colours, the button, an upload through the setup page with
the update password, and a factory reset.

## Stage 9 results

Measured on the board, two ways: `fwb-e2e <board> measure` streams three stand-in lights (210 and 266 LEDs, and a Govee
light of 42 segments) and collects the relay's own statistics, free memory and page times; `firmware/src/bench.rs` times
the per-LED functions with the C++ benchmark's input (results in `bench/results/board-rust.json`).

| what | C++ 0.5.4 | Rust, stage 8 | Rust now | target | |
|---|---:|---:|---:|---:|---|
| colour work, one tick of 266 LEDs, plain | 164 us | 425 us | 170 us | 82 us | **not met** (level with C++) |
| vivid, saturation, blur, dark outside | 466 us | 863 us | 413 us | | |
| the same plus the finishing stage | 676 us | 1186 us | 551 us | 338 us | **not met** (18 % faster than C++) |
| box frame read -> first packet to a WLED | not measured so | not measured | 2.1 ms | under 1 ms | **not met** |
| box frame read -> whole frame sent | about 3 ms | 4.1 ms | 2.5 ms | | |
| building and sending one output frame | | 3.2 ms | 1.6 ms | | |
| free memory while streaming | about 170 KB | 148 KB | 171 KB | not lower | met |
| lowest free memory during the whole end-to-end test | not measured | 59 KB | about 90 KB | | |
| setup page while streaming (median) | not measured | 161 ms | 165 ms | half | unchanged |

The page's time is mostly the network's. There is no C++ figure measured the same way for it or for the first packet
(measured with temporary logging before the last colour changes). The colour improvements after that barely show in the
frame time: sending and the rest of the relay's work are now most of it.

What made the difference:

- **A 32 KB instruction cache** instead of 16 KB: most code runs from flash. The largest single gain (delay 3.7 -> 2.5 ms,
  handing a frame to the network 1.45 -> 0.7 ms).
- **The per-LED work in whole numbers** (1/128 of a colour level). The chip cannot divide decimals, so every division was a
  software routine. A value close to where two levels meet may now round the other way from C++: at most one level, in under
  1 % of the bytes of the recorded output ticks.
- **Loops rewritten after reading their machine code:** a finishing loop for each combination of settings, easing and
  packing in one pass, the blur's ends handled apart, and a shortcut when the colours jump straight to the new ones (as
  with Predict between packets).
- **Instruction scheduling switched on** in the compiler (`firmware/.cargo/config.toml`): off by default for this chip, a
  value was often used in the instruction right after loading it, which makes the chip wait. 5 to 15 % on colour work.
- **Memory:** Wi-Fi code left in flash, eight Wi-Fi receive buffers (as C++ had), Home Assistant run by the main task
  instead of its own, and LED buffers half the size.

Why the other targets are missed: Rust's compiler for this chip cannot use its free-running loops (forcing them fails to
compile) and has no fused multiply-add for decimals. Twice as fast as C++ would take the chip's vector instructions,
which means hand-written assembly and `unsafe`.

The soak: `python tools/soak_log.py <board> --hours 24`, then `--report captures/soak.csv`. The first one passed every
check for 3.4 of its 24 hours (no restart, lowest free memory 127 KB, memory flat) and was then stopped to put the
review fixes on the board. With those fixes the whole test passes there (386 of 386), and the delay measured 2.6 to 2.7 ms
in two runs (2.5 ms in the one run before).

The day-long run was not finished, by decision: the second run, with the fixes, passed every check for 2.0 hours (no
restart, lowest free memory 128 KB, memory flat). Nothing longer than 3.4 hours has been soaked.

## Stage 10: release

Done so far:

- CI builds the Rust firmware (format, lints, the two release files, their checks and the size) and runs the end-to-end
  test against the PC server. **Neither has run on GitHub yet**: that needs the branch pushed.
- A tag publishes the files that CI job built: the update image, the first-install image and their checksums.
  `tools/package_firmware.py` makes and checks them, on this computer too.
- The firmware is built for quad flash mode, as the C++ one was. On the board, updated into the spare slot (so still on
  its C++-era bootloader), the whole end-to-end test passes (389 of 389), the delay measures 2.6 ms and the settings are
  unchanged.
- **The install image and the new bootloader**, written over USB to the board (after a full backup, put back
  afterwards): the firmware starts in quad mode and, with blank settings, opens the setup network. With the settings
  put back the whole end-to-end test passes (389 of 389), an update confirms itself, and one restarted before it did is
  rolled back.

Released without the checks by hand having been done: going through the setup network from a phone, the light's
colours, the button, a factory reset, and an upload through the setup page from 0.5.4 and back with this build.

## Found while testing the C++ firmware

- A normal save made while the setup page's live preview is on (*Pause*, *Save and connect* for MQTT) saves the preview
  too. Home Assistant and the button do not. Decided: the Rust firmware saves only what was asked (stage 5).
- After many restarts while streaming, the board's remembered state of a Govee light was the stream's own (on, full)
  instead of what the light was before, so it stayed on when streaming stopped. Likely cause: the record was written only
  after the light had been switched on, so a restart in that second lost it (not reproduced on a board). Stage 6 writes it before the light is touched.
- Markers (or the finder on a Govee light) on a target that is switched off ask for it to be prepared and handed back
  on every pass of the relay loop. Fixed in stage 6: it is prepared once.
- *Find LEDs* pressed just as a stream starts can take the state of the stream before as what to hand back. Stage 6
  lets the start finish first.

## Removed with the phone calibration

`/calibrate`, `/screen`, `analysis.js`, `calibration.js`, `/api/screen`, `/api/cal/screen`, `/api/map`, the HTTPS server
and its certificate (with the `_https._tcp` mDNS entry), the `atoms3-phonecal` build.

Kept: calibrated layouts already stored on a board keep working and keep exporting and importing. The LED finder and the
red/blue markers never used the camera and stay. The setup page no longer offers the camera calibration (in the C++ tree
too, where its `atoms3-phonecal` build still serves `/calibrate`).

## Stages

| # | stage | done when | state |
|---|---|---|---|
| 0 | Workspace, strict lints, CI job | format, lint and tests pass | done |
| 1 | Core: frame decoding and DDP headers | golden vectors pass | done |
| 2 | End-to-end test, run against the **C++** firmware | every row of [FEATURES.md](FEATURES.md) passes, or is a written manual step | done |
| 3 | Smallest Rust firmware on the board: joins Wi-Fi from the stored settings, answers `/api/status` | uploaded through the C++ setup page, then C++ uploaded back through it; settings unchanged | done |
| 4 | Core: layouts, colour pipeline, timing stages, helpers | every golden vector kind passes | done |
| 5 | Settings: model, flash keys, validation, config, export and import | the configuration tests pass on the PC | done |
| 6 | Relay: WLED and Govee outputs, TV off, fades, test pattern, markers, finder | the relay tests pass on the PC | done |
| 7 | Web API, setup page without phone calibration, MQTT and Home Assistant | the whole end-to-end test passes on the PC | done |
| 8 | Firmware: setup access point, mDNS, LED, button, updates | the whole end-to-end test passes on the board | done |
| 9 | Speed pass and a day-long soak | the targets below, measured | done, but for the full-length soak |
| 10 | Release: CI builds the image, docs updated, C++ removed | | released as 0.6.0 |

Stage 3 is early on purpose: booting a new ESP-IDF application on the old bootloader is the biggest risk.

## Performance targets

Baseline figures are from the C++ firmware on the board (`bench/results/board-after.json`, [PERFORMANCE.md](../PERFORMANCE.md)).

| what | C++ 0.5.4 | target | how |
|---|---|---|---|
| Colour work, one tick of 266 LEDs (plain / everything on) | 164 / 676 us | half | fixed-point pipeline; measured per function on the board |
| Sync Box frame read -> packet to a WLED handed to the network | about 3 ms | under 1 ms | relay alone on its core, no lock held across network or flash |
| Free heap while streaming | about 170 KB | not lower | |
| Setup page answer while streaming | to be measured in stage 2 | half | web server on the other core |

What the firmware cannot change: the box's own smoothing, and the access point delivering its packets in bursts about
every 100 ms. Those are most of the delay you can see, so a faster firmware alone will not look dramatically different.
LLVM's Xtensa backend is also younger than GCC's, so the first Rust build may be slower until it is tuned; the figures
above are accepted only when measured.

## Building on Windows

```text
powershell -ExecutionPolicy Bypass -File firmware\build.ps1
```

writes `firmware\out\fancy2wled-atoms3-<version>.bin` (for the setup page's update), `...-install.bin` (a first install
over USB, `espflash write-bin 0x0`, which erases the settings) and `SHA256SUMS.txt`, and checks them. It needs:

- the *Visual Studio Build Tools* (C++ workload): Espressif publishes the Xtensa compiler for Windows only for MSVC;
- Python, `espup install --targets esp32s3 --std`, `cargo install ldproxy`, and `espflash`;
- a build directory with a short path and no spaces (ESP-IDF cannot use others): `C:\fwb-target` unless
  `CARGO_TARGET_DIR` says otherwise. ESP-IDF and its compilers go to `%USERPROFILE%\.espressif`.

The host crates build with the `x86_64-pc-windows-gnu` toolchain and need none of this.
