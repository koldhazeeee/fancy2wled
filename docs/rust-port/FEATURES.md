# Feature checklist and end-to-end coverage

The end-to-end test (`crates/fwb-e2e`, stage 2) treats the relay as a black box. It plays the Sync Box, stands in for
WLEDs, a Govee light and an MQTT broker, drives the web API, and checks what comes out. It runs against the C++ firmware
on the board, the Rust build on a PC, and the Rust firmware on the board. It saves the board's settings first and puts
them back afterwards.

`auto` = checked by the test. `hand` = needs a person (a button, an LED, an access point), with written steps.

| # | feature | checked by | C++ | Rust |
|---|---|---|---|---|
| **Sync Box input** | | | | |
| 1 | Decode both boxes' frames, all key sizes | auto | | |
| 2 | Ignore damaged and foreign datagrams; count them; diagnostics file | auto | | |
| 3 | Only accept one box address; report others | auto | | |
| 4 | Mirror left and right | auto | | |
| 5 | Box zones: first and newer box | auto | | |
| 6 | Box speed detection; scene cuts; arrival statistics | auto | | |
| **WLED output** | | | | |
| 7 | DDP RGB and RGBW, offsets, chunking, push flag, sequence | auto | | |
| 8 | Keep-alive for a still picture; nothing when unchanged | auto | | |
| 9 | Turn on and set brightness at start; hand back at stop | auto | | |
| 10 | Two targets on one WLED hand back once | auto | | |
| 11 | Up to four targets, 2000 LEDs; add and remove | auto | | |
| 12 | Names resolved, and followed when the address changes | hand | | |
| **Layouts** | | | | |
| 13 | Straight run: side, direction, TV part | auto | | |
| 14 | Loop: corner, direction, sides, shift | auto | | |
| 15 | Single colour: four modes, five zone sets | auto | | |
| 16 | Stored calibrated table | auto | | |
| 17 | Smooth beyond the TV; zone edge sharpness; picture map and usage | auto | | |
| **Look** | | | | |
| 18 | Brightness, gamma, saturation, temperature, vibrance, box levels | auto | | |
| 19 | Per target: brightness, saturation, white balance, vivid, linear light, blur, dark outside | auto | | |
| 20 | Smoothing over time; Reaction boost; output rate | auto | | |
| 21 | Motion smoothing; adaptive smoothing; Predict between packets; snap on cuts | auto | | |
| 22 | Black cut-off, hold steady, dither, limit flashes, fade in and out | auto | | |
| **Behaviour** | | | | |
| 23 | TV off: do nothing, hand back, switch off | auto | | |
| 24 | Box silent: hand back; pause and resume | auto | | |
| 25 | Test pattern, markers, light a zone, LED finder | auto | | |
| 26 | Lights handed back before a restart or update | auto | | |
| **Govee** | | | | |
| 27 | Discover and check a light | auto | | |
| 28 | Stream per segment, rate limit, restore state, restore after restart | auto | | |
| **Web** | | | | |
| 29 | Setup page and stylesheet, compression, ETag, 304 | auto | | |
| 30 | Status, Home Assistant summary, zones, live lights | auto | | |
| 31 | Settings: save, live preview, revert, validation errors | auto | | |
| 32 | Export (with and without secrets) and import versions 1 and 2 | auto | | |
| 33 | Page password, lockout, JSON-only POSTs | auto | | |
| 34 | WLED discovery and check | auto | | |
| **Home Assistant** | | | | |
| 35 | Discovery, state, availability, every command topic | auto | | |
| 36 | Ambient colour; performance statistics | auto | | |
| **Board** | | | | |
| 37 | Setup access point, captive portal, Wi-Fi scan and save | hand | | |
| 38 | Status LED colours; button tap and factory reset | hand | | |
| 39 | Update over Wi-Fi: password, lockout, bad files, rollback | auto + hand | | |
| 40 | Reboot, factory reset, reset reason | auto + hand | | |
| **Upgrade** | | | | |
| 41 | C++ -> Rust over Wi-Fi keeps every setting | auto | | |
| 42 | Rust -> C++ keeps every setting | auto | | |
