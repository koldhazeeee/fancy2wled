# Changelog

What changed in each release, written for someone deciding whether to update. Updating over Wi-Fi keeps your settings (new settings start at a safe
default). Anything you may want to check after updating is marked **After updating**. The full list of commits is on the
repository's releases page.

## 0.7.1 - 2026-12-22

Tightening after a security review. Nothing found let anyone into a board.

* Releases are built with exact, checked versions of the tools and nothing kept from earlier builds, and the signing tool signs only the files that
  build made from the tagged commit.
* Fix: a file upload is refused while an update from the internet is on its way.
* Refusals shown on the setup page are always shown as text.

## 0.7.0 - 2026-12-22

The board can update itself from the project's releases, so there is no file to download first.

* New: **Check for updates** on the setup page (Device tab, *Firmware updates*). If a newer release is there, **Update to ...** downloads it and installs
  it, with your update password, and the same rollback as an upload.
* New: **Check by itself every 12 hours** (off unless you tick it). The check waits while the lights are following the picture.
* Only a release **signed by the project** is installed: the signing key is not on GitHub, so a file swapped there is refused.
* Nothing is fetched from the internet unless you press the button or tick the box. Uploading a file by hand works as before, for a board you keep off
  the internet.

**After updating:** this version has to be uploaded by hand once; the button works from then on.

## 0.6.0 - 2026-12-22

The firmware has been rewritten in Rust. Update from the setup page as usual (*Firmware updates*, `fancy2wled-atoms3-0.6.0.bin`): your settings,
calibrated layouts and Home Assistant entities are kept, and uploading the 0.5.4 file takes you back.

**After updating:**

* **The phone-camera calibration is removed**, with its pages, its HTTPS server and the `phonecal` build. A layout you already calibrated keeps working
  and is still exported and imported, but it cannot be measured again.
* **PlatformIO no longer builds or pushes the firmware** (`pio run -e atoms3-ota`). Update from the setup page.
* **A script that searches for lights or asks a device something** (`/api/wifi/scan`, `/api/wled/discover`, `/api/wled/info`,
  `/api/govee/discover`, `/api/govee/info`) must now send the header `X-Fwb-Page: 1`.
* **The relay answers only under its IP address or a home network name** (no dot, or ending in `.local`, `.lan`, `.home`, `.home.arpa`, `.internal`,
  `.localdomain`, `.fritz.box`, `.attlocal.net`, `.mynetworksettings.com` or `.speedport.ip`). Anything else is refused.
* Reload a setup page tab that was open during the update.

Security:

* Another website can no longer reach the relay through your browser: changes must come from the relay's own page as `application/json`, unknown host
  names are refused, and the searches and questions to devices need the page's header.
* Requests and replies from the network are limited in size and nesting, so an oversized one cannot restart the board.

Fixes:

* A Govee light that missed the message to switch it on is asked again for a few seconds, instead of staying dark for the whole stream.
* A save made while a live preview is open writes only what the save asks for, not the whole preview.
* A light that could not be reached when it was to be handed back (a router restarting, for example) is tried again for about five minutes, and the
  state from before the stream is kept until then.
* A Govee light's state from before the stream is recorded before the light is switched on, so a restart at any moment cannot lose it.
* While the board is off the network it leaves the lights as they are, and rejoins at once.
* Markers on a switched-off target switch it on once, not over and over; *Find LEDs* pressed as a stream starts no longer keeps the stream's state as
  the one to hand back.

New:

* A release has a second file, `-install.bin`, to set up a new board over USB with `espflash`, with no build tools.

Speed and memory are about the same as 0.5.4: do not expect a visible difference. The firmware file is larger (1.9 MB of a 3.3 MB slot), and a colour
may differ from 0.5.4's by one level out of 255.

## 0.5.4 - 2026-12-05

Where a newer Sync Box looks on the screen, measured, and lights that follow it:

* New: **Box zones** (setup page, Status, next to *Mirror the picture left/right*; `box.layout` = `first` or `newer`). Measured with a laptop feeding known
  pictures into a newer Sync Box: it looks at four windows along each edge, and its corner zones belong to the sides, where the first box has six windows
  across. With *Newer Sync Box* every generated layout and a new phone calibration place the zones where that box looks, so LEDs near the corners and along
  the sides follow the right part of the picture, and the picture map on the Layout view shows that box's windows. Default *First Sync Box* (nothing
  changes). **After updating**, if you have a newer box: choose it, and calibrate again with the phone if you use phone calibration (a stored
  calibration keeps the positions it was made with).
* Docs: PROTOCOL.md describes the newer box: where it looks, its LED Strip Position and Aspect settings, its level curve and what its app settings do to
  the broadcast.
* Sync probe (`tools/sync_probe`): a `bars` suite (letterbox and pillarbox pictures) to see how the box treats black bars.

## 0.5.3 - 2026-12-05

Support for a newer Sync Box, which changed what it broadcasts:

* Fix: newer Sync Boxes no longer make the lights flicker. A newer box sends the colour key slightly differently (the key's last byte is sent with
  its lowest bit flipped, the true one is in header byte 7). The relay used the sent copy, so it threw away about one frame in seven (counted as
  *new layout*) and showed about one colour value in seven off by one in the rest, a different set every frame: in dark scenes, dim LEDs flickered.
  The relay now takes the key's last byte from header byte 7, which decodes the older box exactly as before.
* New: **Mirror the picture left/right** (setup page, next to *Only accept this box*; `box.mirror` in the settings). A newer box sends its picture
  mirrored, so colours from the right of the screen showed up on the left of the lights. Tick it once and every target follows the right side again,
  without recalibrating. Off by default. **After updating**, if you have a newer box: check that the lights follow the right side of the picture, and tick it if not.
* New: **Predict between packets** (Look; `look.predict`, off by default). A newer box sends about 25 frames a second, but Wi-Fi still hands them over in
  batches about every 100 ms, and the lights held the newest one in between. With this on they keep moving between batches along what the box will send next,
  without any added delay: in a simulation of the newer box, slow pans were 2.2 times smoother and 36 % closer to the picture. Try it on your lights: on real
  video it adds some movement that the numbers cannot judge. Not used while Motion or Adaptive smoothing is on. See [docs/LATENCY.md](docs/LATENCY.md).
* Better: Reaction boost no longer boosts a change of one level between two packets (the box's rounding), which made dark scenes shimmer slightly.

## 0.5.2 - 2026-11-25

Smoother lights while settings change, and a restart that hands the lights back, found in a second review (measured on the board with the atoms3-tickstat build):

* Faster: saving a setting no longer stalls the lights. Writing the settings to flash took about 40 ms while holding what the relay needs for every frame, so every
  save (each Home Assistant command, a tap on the button, *Save* on the page) cost one or two frames. The write now happens outside it: the relay waits under
  half a millisecond.
* Faster: ending a preview (stopping the rainbow test, unticking *Preview on the lights*, leaving the page) no longer stalls the lights for 172 ms (about five
  frames). The saved settings are put back from memory instead of being read from flash again.
* Fix: a restart (from Home Assistant, the setup page or a factory reset) now hands every light back first, as when the stream stops. Before, a WLED stayed as the
  stream had left it: switched on, at the stream's brightness, even if it had been off. An update pushed with PlatformIO (espota) now hands the lights back
  reliably before it starts, too.
* Less work for the board: with updates over Wi-Fi switched on, it no longer allocates and frees 1.4 KB more than a hundred times a second looking for an
  update; and Home Assistant's check for renamed targets runs once a second instead of on every pass of the relay.
* The setup page no longer asks the board for its status every 2.5 seconds while its tab is hidden (a forgotten tab kept one of the board's two web connections
  busy). It catches up as soon as the tab is shown again.

## 0.5.1 - 2026-11-25

Fixes for lights that were not put back the way they were, found in a review of 0.5.0:

* Fix: two targets on the same WLED (two runs of one strip) left it switched on after the hand-back even when it had been off. The second target read the WLED
  after the first had switched it on and put back that state last. Now they share the state from before the stream, and the WLED is handed back once, when the
  last of them stops (until then a target that stops goes dark).
* Fix: when a WLED answered but its on / off state could not be read (a timeout), the hand-back switched it off at brightness 0. The state is now asked twice, and
  when it is still unknown the WLED is only taken out of streaming, not switched off. The setup page's *Check this WLED* no longer says "currently off" then.
* Fix: the LED finder and the markers on a Govee light switched it on before its state had been read, so it was handed back on even when it had been off. They
  now wait, like the picture already did.
* Fix: running the LED finder on a WLED that was being streamed to made the stream's own state ("on") the one handed back for good.
* Fix: the setup page showed a WLED's name and version as markup. Anything on the network that answers at the address you check could have run script in the
  page. They are shown as text now, and so are the error messages.
* Fix: a change from Home Assistant, the button or a new page password while *Preview on the lights* was open also saved the preview, which could then not be
  reverted. Now only the change is saved; the preview stays a preview.

## 0.5.0 - 2026-11-14

* Fix: switching the dark-scenes stage (Black cut-off, Hold steady, Dither) off now gives its memory back (37 bytes per LED, about 19 KB on four targets); before,
  it stayed allocated until the next restart.
* **Blend in linear light** (Lights, Colour; experimental, off by default): mixes neighbouring zones the way light adds up, so the LEDs between two colours
  keep their brightness. Try it with *Preview on the lights*; it doubles that target's colour work (still about 1.5 % of the board).
* **An optional password for the setup page** (Device tab; off by default): every change then needs it (asked once per browser tab), reading the page does
  not. It keeps other people and devices on your network from changing the lights; it travels in plain text, so it is no protection against someone reading the
  network. Five wrong tries lock everything for a minute; a factory reset clears it. See [SECURITY.md](SECURITY.md).
* **Limit flashes** (Look, Timing; off by default): no part of the lights may brighten or darken faster than you set, so explosions and strobes in a film do not
  flash the room. At 50 a change from black to white takes half a second (0.37 s measured on the board for the box's white, against 0.05 s without).
* **Colour temperature, vibrance and white balance** (all off by default): a warmer or cooler white for every light (Look, Colour; about 3250 K to 9200 K,
  nothing clips), vibrance that strengthens dull colours more than strong ones without changing the brightness (Look, Colour), and a red / green / blue gain per
  target for a light whose white does not match the others (Lights, Colour). Temperature and vibrance are in Home Assistant too.
* **Box levels** (Look, Colour; off by default): give back the 26-28 levels the Sync Box takes off every colour, so white reaches full white, and optionally
  stretch limited-range video to full range. What the box cut to black stays black.
* **Getting started** (Status): until a board is set up, a short checklist (find the WLED, where the LEDs are, the TV part, the rainbow test, lock to the box),
  ticked by itself as each step is done, with a button to the right place. *Hide this* puts it away for good.
* **Ambient colour for Home Assistant** (Home Assistant tab, off by default): a sensor with the picture's colour (average, dominant, ambient tone or lightest
  part), updated at most twice a second when it changes, so an automation can colour any light with the picture, even one this board cannot drive.
* **One colour for a lamp or a bulb** (Lights, Layout: *One colour for the whole light*): every LED or segment of the target shows one colour worked out from the
  picture: the average (each zone weighed by the size of the window it looks at), the dominant colour, the ambient tone without the highlights, or the lightest part,
  from the whole picture or one edge. Works for a WLED and for a Govee light. Checked on the board with all three of 210 LEDs showing the same colour in each mode.
* **Home Assistant**: every Look setting is there now: Box speed, Motion smoothing, Adaptive smoothing, Output rate, Black cut-off, Hold steady and Fade in
  and out as numbers, Dither and Snap on scene cuts as switches (before, only gamma, saturation, smoothing, boost and smooth beyond the TV).
* Setup page: a field you changed is marked *not saved* beside its name until you save, and screen readers hear each slider's value as the page shows it
  ("60%", "0.6 s", "off"). The colours were checked against WCAG AA in both themes (all text at 4.6:1 or better).
* **Network and Sync Box** (Status, a fold-out under the status): how the box's packets arrived over the last minute (packets a second, how many came in
  bursts, how many were lost, and a bar chart of the gaps), the Wi-Fi signal and channel, and the board's uptime and memory, always counted (before, the gaps were
  only collected with Performance stats on, and only sent to MQTT). `/api/status` has them as `box.net`, `channel`, `heapMin`, `heapBig` and `stackLoop`.
* **What the lights show now** (Lights, Layout): under the picture map, a strip per target with the colours it is showing at this moment, after every setting, so
  blur, zone edges and the dark-scenes stage can be tuned from the sofa. `GET /api/leds` gives the same (up to 120 colours per target).
* **Presets and compare** (Look): *Quick*, *Smooth*, *Calm* and *Defaults* fill in the timing and dark-scene settings (Box speed, brightness and colour are left
  alone), a double-click on a setting's name resets just that one, **Preview on the lights** shows Look changes on the real picture as you make them (before, only
  during the rainbow test), and **Hold to compare** shows the saved look while held. Unticking or leaving without saving puts the saved look back.
* **Timing is one choice now** (Look): *How the lights move* picks Follow the box, Motion smoothing or Adaptive, and shows only that one's sliders, instead of
  four sliders that partly cancel each other out. Your settings are unchanged: the page works the choice out from them. The Settings check no longer lists settings
  that the chosen way does not use.
* **Fix: a WLED was not handed back when the Sync Box went silent** (unplugged, crashed, lost from Wi-Fi) while the picture stood still. The relay kept it in
  realtime mode with the last picture, resent every second, until the box came back. It happened when every target was a WLED (a Govee target hid it). Found
  on the board: 0.4.12 still sent frames 7 s after the box went quiet; now the WLED is handed back after the usual 4 s.
* **Fade in and out** (Look, When the TV is off; off by default): the lights fade to black before they are handed back (TV off, paused, box silent) and fade in
  when the picture comes back, over up to 2 seconds, instead of switching at once. Checked on the board with a 1 s fade.
* **Snap on scene cuts** (Look, Timing; off by default): when half the picture or more jumps at once, the lights show it straight away instead of smoothing into
  it, whatever the timing setting, so cuts look like cuts while movement stays smooth. With Motion smoothing 100 a cut arrives in about 17 ms instead of 54. The status
  counts the cuts the relay sees (`box.cuts`).
* **Adaptive smoothing** (Look, Timing; off by default): smooths small changes and lets big ones through, so a calm scene stays calm and a cut or a flash reaches the
  lights at once. At 50 it is smoother than the default Smoothing over time 0.5 (on recordings of a real box and on a slow pan) with no extra delay on a big change; a
  small change (20 levels) is half way after about 0.12 s. It is the One Euro filter, tested against an independent Python version.
* **Output rate** (Look, Timing): 30 (default), 45 or 60 frames a second while the lights move, so Motion smoothing steps more finely. *Smoothing over time* feels the
  same at any rate (it used to be tied to the rate, which was fixed at 30). The Settings check points out a WLED whose own refresh rate is below the chosen rate, and
  that Motion smoothing is smoothest at 100.
* **Fix: Motion smoothing jumped after a lost packet instead of sliding.** After a gap in the Sync Box's packets (Wi-Fi drops some) the next picture was placed on
  the motion clock before it had arrived, so the lights jumped to it. On recordings of a real box Motion smoothing 100 is now **2.5 times smoother**, and nearly twice
  on a slow pan. **After updating:** with Motion smoothing on, movement is smoother and on average a little later (half way about 54 ms after a picture arrives
  instead of 20; that is the delay it was always meant to have). Figures for every timing setting: `python tools/smoothness.py`, table in
  [docs/LATENCY.md](docs/LATENCY.md).
* **An open setup page no longer makes the lights stutter.** While the page was open (and more while editing a layout) the web server could stop the relay for up to about
  3 milliseconds in the middle of an output tick. The relay now runs above the web server, and the picture map's recount no longer holds the relay up: with a page open and
  being edited, the worst tick on the board went from 3.3 ms to 0.7 ms, the same as with no page open ([docs/PERFORMANCE.md](docs/PERFORMANCE.md)).
* Behind the scenes: the colour work of an output tick (mixing, saturation, blur, easing, the finishing stage, packing) moved from the relay into the tested core
  (`targetOutTick`), so the whole chain is now tested on a PC. The LED output is byte for byte the same (36 fixed pictures on the board, and a frozen copy of the
  0.4.12 code compared over 21,000 random ticks) and it is not slower on the board (212 against 214 microseconds per tick on four real targets).
* The README shows a 14-second animation of the lights following the picture (an animated image, so it plays on the README itself), with a 1080p video file to download, so people can see the result before setting anything up. No sound, no metadata.

## 0.4.12 - 2026-11-06

* **The setup page has a navigation bar, and no long scroll.** It used to be one page about eleven screens tall on a phone; it is now five sections in a bar at the top, one shown at
  a time, and the tallest view is about two and a half screens:
  **Status** (the picture the Sync Box is sending, large and live, with how everything is doing), **Lights** (the target you pick, in three views: *Connection*, *Layout* with the
  picture map beside the steps, and *Colour*), **Look** (the sliders in groups, the settings check and the TV-off settings), **Home Assistant** and **Device** (firmware updates, backup,
  restart). The Save bar is there on Lights and Look. The small picture in the bar is the live picture too, whichever section is open, and the Look tab shows how many notes the
  settings check has. The long help texts are one-line disclosures that open in place; nothing was removed. The address keeps your place (`#lights/layout`), so Back and a bookmark
  work, and the arrow keys move between the tabs. Two columns on a wide screen. Every setting is where it was, just regrouped; nothing about the board's behaviour changes
  (the page asks the board for the live colours once a second even when the map is not open, twice a second while it is).

## 0.4.11 - 2026-11-05

* **Faster output, same lights.** The colour work of an output tick (mixing the LEDs from the zones, blur, saturation, easing, the Dark scenes stage) is about 1.8 times faster on
  the board, measured on the real ESP32-S3 and on the author's real three targets (392 to 216 microseconds per tick; 473 to 247 with Smoothing over time at 0.5). While a target
  eases toward a picture that has not changed it no longer recomputes the LEDs (38 to 52 % of ticks on the real setup). Reaction boost works its factor out once per packet. The LED
  output is byte for byte the same as before (checked on the board with 36 fixed pictures, and by comparing every optimised function with its original on random input). It costs
  about 6 KB of flash and 1.2 KB of RAM. Dead code removed. The method, the benchmarks you can run yourself and every number are in [docs/PERFORMANCE.md](docs/PERFORMANCE.md).

## 0.4.10 - 2026-11-05

* **Dark scenes and flicker** (setup page, Look; all off by default, so nothing changes until you use them). A last step on the colours, after Reaction boost, smoothing and
  Motion smoothing so it does not fight them:
  **Black cut-off** (an LED whose brightest colour is below N levels goes completely dark, so dark noise stays black; one level of hysteresis so it does not flicker at the edge),
  **Hold steady** (a colour keeps its value until the picture has moved it by more than N levels, which stops a steady scene flickering by one level; a fade to black still
  reaches black) and **Dither** (while the colours move, the rounding error is carried to the next frame so slow fades and dark scenes show the steps between whole levels).
  On the real board, with noise in a dark picture: 84 flickering changes without it, 1 with a cut-off of 8. The Settings check points out Dither together with a Hold steady
  of 1 or more, where it does nothing. Checked against an independent Python version on 30 simulated sequences, under the sanitizers, and on the board.

## 0.4.9 - 2026-11-05

* **The relay measures the Sync Box's Speed of Diffusion** from the picture changes it sees (scene cuts, flashes): after a sudden change the box's second step is (1 - speed)
  times its first. The latest 24 such measurements vote for their speed (which copes with real video that keeps moving after a cut), and the answer shown is held steady against flicker. The setup page shows the result under
  *Box speed* ("Measured from the Sync Box: about 75 %"), and the *Settings check* warns when your *Box speed* is 10 % or more away from it, so Reaction boost does not undo the
  wrong amount of smoothing. **Advice only**: nothing the relay does with the colours changes. It says no value stands out yet until the vote is clear, and cannot measure below
  about 20 %. Checked on recordings of the real box (40 %, 75 % with a TV programme, 100 %) and on simulated boxes with lost packets; see [docs/LATENCY.md](docs/LATENCY.md). The
  status has the numbers as `box.speed`.
* **Repository files for going public:** SECURITY.md (never expose the relay to the internet: everything is plain text and the setup page has no password), CONTRIBUTING.md,
  issue forms and a pull request checklist, THIRD_PARTY_NOTICES.md, a tested-with list in the README, read-only permissions for CI and Dependabot for the GitHub Actions.

## 0.4.8 - 2026-11-05

* **Fix: a Govee light that was off before sync came back on after a pause.** The relay read the light's state in the background while its first colour frame
  (which also switches streaming on) was already on its way, so the light was already on when its state was read and was handed back on. A Govee light now gets no frames
  until its state has been read. A light that was on still comes back on at its own brightness. Found by reproducing it on a real light and logging what the board read.

## 0.4.7 - 2026-11-05

* **Only accept this box** (setup page, status card): locks the relay to your Sync Box's address, so no other device on the network can send it colours. If the box gets a new
  address from your router the page says frames from another address are being ignored and offers to follow it. An address that is not an IP address (a name, `0.0.0.0`, a typo)
  is refused, because it would silently switch the lock off. **After updating:** nothing changes until you press the button.
* **Last restart**: the setup page (Device) and the diagnostics file say why the board last restarted: power, a restart, a crash, a watchdog or a brownout. A crash, watchdog or
  brownout is called out in the status line.
* Behind the scenes: releases are published only after every test passes and need a changelog section for the version, whose text becomes the top of the release page;
  the firmware size is checked in CI (fails above 90 % of the update slot; now 34 % and 35 %); the parsers that read network input are fuzzed under sanitizers; the build is pinned.

## 0.4.6 - 2026-11-04

* **Settings check**: a card on the setup page that looks at your settings (saved or not) and says what is wrong (**Fix**) or could be better (**Tip**): a Reaction
  boost that does nothing, settings that Motion smoothing overrides, a box left at its slow default speed, a TV part that is missing or outside the run, two targets
  driving the same LEDs of one WLED.

## 0.4.5 - 2026-11-04

* **Click a zone on the picture map to light the LEDs that follow it** on your WLED strips (white, 8 seconds, click again to switch it off). Govee lights are not
  included.
* README: a new section, "What the Sync Box sends", with what was measured about the box (see 0.4.4).

## 0.4.4 - 2026-11-04

* **The zones are now placed where the Sync Box really looks.** It does not cut the picture into an even 6 x 4 grid: each zone is an exact average over one window
  (thin bands along the top and bottom, a gap in the middle, two tall windows per middle row, 60 px strips at the sides). The top and bottom edges moved by about 2 %;
  the **left and right edges changed more** (the corner zones are at 3 % and 97 % of the height, not 12 % and 87 %). The picture map draws the real windows.
  **After updating:** LEDs near the side corners of a left or right strip will look a little different. That is the fix.
* **Box speed** (Look): set it to the number in the Sync Box app's *Speed of Diffusion* (default 40). **At 100 % the box does not smooth at all**, which is the best
  setting for a low delay. *Reaction boost* now undoes the box's smoothing exactly at any speed, and copes with packets Wi-Fi dropped. **After updating:** if you changed the
  box's speed, enter the same number here; a boost does nothing at a box speed of 100.
* `tools/sync_probe`: shows known pictures to a box and reports its delay, smoothing, levels and the window each zone looks at (flicker tests can be left out).

## 0.4.3 - 2026-11-04

* **Motion smoothing** (Look, off by default): slides the lights from one Sync Box picture to the next instead of jumping, so movement is about 2.7 times smoother. It adds
  delay (about 60 ms later than a Reaction boost of 60 %), and replaces *Smoothing over time* and *Reaction boost* while it is on.
* **Blur along the strip** (per target, off by default): softens the steps between zones.
* **Delay to the lights**: a panel in the status card shows, for each target, the time spent on the board, the network and the strip; `tools/latency_e2e.py` measures the
  whole delay from the box to a WLED strip.
* Faster: a still picture costs less CPU, Govee lights skip colour work between their frames, and the vivid blend is cheaper.

## 0.4.2 - 2026-11-03

* **Govee**: known models fill in their segment count (H61C3 and H61B5), a "part of the strip in use" with an option to keep the rest dark, and a **segment finder** to see
  where a segment starts and ends.
* The setup page loads about three times faster (compressed, cached, no waiting on small replies).
## 0.4.1 - 2026-11-03

* A button that lights the **middle LED of the TV part**, to check the strip is centred on the TV.
* Fix: after the board restarted while streaming to a Govee light (update, crash, power cut), the light was left on at the stream's brightness. It is now handed back.

## 0.4.0 - 2026-11-03

* **Better colours on a long strip** (per target): *zone edges* (smooth blend or one hard block of LEDs per zone), *vivid blending* (blend along the colour wheel so red and
  green meet in bright yellow, not muddy brown) and *saturation*.
* The picture map shows the **live colours** the box is sending.

## 0.3.1 - 2026-11-03

* A calmer, minimal setup page that works on a phone and a desktop, with a light and a dark theme.
* The picture map counts a Govee light in segments.

## 0.3.0 - 2026-11-02

* **Govee lights as targets**: followed per segment over the LAN, with the same layouts and picture map as a WLED.

## 0.2.0 - 2026-11-02

* **Firmware updates over Wi-Fi**: upload on the setup page or push with PlatformIO. Off until you set an update password; a firmware that fails to start is undone by
  the board itself.
* **Follows the TV's power**: when the picture stays black the WLEDs are handed back, or switched off, and return with the first colour.
* A WLED can be given by **name**; the board looks it up again every minute, so a new address from your router is found again.
* A **picture map** that shows which zones each target follows; multiple targets; Home Assistant lights for each target; configuration export and import.
* The relay tells you when a Sync Box firmware update changes what it sends (setup page, LED, Home Assistant) and can give you a diagnostics file.
* Faster: frames are sent the moment they arrive, plus an optional **Reaction boost**.
* GitHub releases are built from version tags.

## Before 0.2.0

The first state of the project: an ESP32-S3 (AtomS3 Lite) that listens to the Sync Box's broadcast and streams the colours to a WLED over DDP, with Wi-Fi setup and a
setup page, and an optional build with auto-calibration from a phone's camera.
