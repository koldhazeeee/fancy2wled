# Fancy2WLED

[![CI](https://github.com/koldhazeeee/fancy2wled/actions/workflows/ci.yml/badge.svg)](https://github.com/koldhazeeee/fancy2wled/actions/workflows/ci.yml)

Make a **WLED** strip follow your **FancyLEDs Sync Box** (HDMI ambient light). A small ESP32-S3 board listens to the
box's wireless sync broadcast and relays the colours to your WLED, so the box's own LED strip is not needed to feed
your lights and no PC has to stay on.

<p align="center"><img src="docs/images/demo.webp" alt="A TV playing moving colours, with the lights around it following the picture" width="720"></p>
<p align="center"><sub>The lights around the TV follow the picture (14 seconds, no sound, loops). A <a href="docs/video/demo.mp4">1080p version</a> is in the repository: GitHub does not play video files on its file pages, so use <b>Download raw file</b> there.</sub></p>

> ### Never expose this to the internet
> Everything the relay does on the network is **in plain text** (the setup page is plain HTTP, the Wi-Fi password you type at first setup, the update password, the MQTT
> login, the commands to your WLEDs and Govee lights) and **the setup page has no password unless you set one** (Device tab; it is plain text too). Keep it on a network you trust: **no port forwarding, no DMZ, no UPnP, no
> public tunnel or reverse proxy.** Press **Only accept this box** on the setup page so no other device on your network can send it colours. Details and how to reach it
> from outside safely (a VPN): [SECURITY.md](SECURITY.md).

* Runs entirely on an **M5Stack AtomS3 Lite** (about 8 USD). No cloud, no app, no PC.
* **Set up from your phone**: join the board's Wi-Fi, pick your network, find your WLED. Done.
* **Up to four targets**: a strip behind the TV, a cabinet light, a second WLED. Each has its own LEDs, its own part of the picture
  to follow (the top, bottom, left or right edge, or all the way around) and its own brightness. One WLED can serve several targets.
* **See what each target follows**: a *picture map* on the setup page draws the Sync Box's 24 zones **where each one really looks at the picture** (not an even
  grid, see [What the Sync Box sends](#what-the-sync-box-sends)) with the zones every target pulls from, each zone filled with the colour the box is sending **live**
  and each target a coloured bar under the zones it follows (shaded by how many of its LEDs use the zone). **Click a zone** to light the LEDs that follow it on your
  WLED strips. It redraws as you edit, before you save; the live colours are fetched twice a second while the map is on screen and once a second otherwise (the little picture in the page's top bar shows them too).
* **A settings check**: a card on the setup page looks at your settings, saved or not, and says what is wrong (**Fix**) or could be better (**Tip**): a Reaction
  boost that does nothing, settings that Motion smoothing overrides, a box left at its slow default speed, a TV part that is missing or outside the run, or two targets
  driving the same LEDs of one WLED.
* **Lock it to your Sync Box**: by default the relay follows Sync Box frames from any device on the network (the frame format is public). A button on the setup page,
  *Only accept this box*, locks it to the box's address; if the box later gets a new address the page tells you and offers to follow it.
* **Knows why it restarted**: the setup page and the diagnostics file say whether the board last started from power, a restart, a crash, a watchdog or a brownout.
* **Govee lights too**: a target can be a Govee light on your network (LAN control), followed per segment like a WLED strip ([docs/GOVEE.md](docs/GOVEE.md)).
* **Updates over Wi-Fi**: after the first USB install, press **Check for updates** on the setup page and update with a click (only releases signed by the
  project are installed), or upload the file yourself and keep the board off the internet. Off until you set an update password;
  a new firmware that fails to start is undone by the board itself ([Updating](#updating)).
* **Follows the TV's power**: the Sync Box sends no TV-off signal, but its picture goes completely black when the TV is switched off (including by CEC). After
  a delay you choose (15 s by default) the WLEDs are handed back to how they were, or switched off, and they return with the first colour. Home Assistant gets a *TV on* sensor.
* **Find your LEDs by sight**: a block of lit LEDs you slide along the strip, and red / blue markers that show where the run and the TV
  part start and end.
* Streams ~30 fps to WLED over DDP, with smoothing, brightness/gamma/saturation, **motion smoothing**, and a way to **undo the box's own smoothing** (set the box's
  *Speed of Diffusion* to 100 %, or tell the relay its speed and use the **reaction boost**) so the lights are not a fraction of a second behind ([why the lights lag](docs/LATENCY.md)).
* **Tells you when the box changes**: if a Sync Box firmware update changes what it broadcasts, the relay says so (setup page, red LED, Home Assistant) and
  can give you a diagnostics file, instead of just looking like a switched-off box ([docs/RESILIENCE.md](docs/RESILIENCE.md)).
* **Written in Rust** (from 0.6.0). A board running the earlier C++ firmware updates from its setup page and keeps its settings.

## Screenshots

The setup page you open from your phone or PC (here with made-up sample data; follows your system's light or dark setting). A bar at the top holds its five sections, **Status** (the picture the Sync Box is sending, and how everything is doing), **Lights** (each target: connection, layout, colour), **Look**, **Home Assistant** and **Device**, so nothing needs a long scroll; the small picture in the bar is the live one too:

<p align="center"><img src="docs/images/overview-dark.png" alt="The setup page: the bar with its five sections, the live picture the Sync Box is sending, and the status" width="640"></p>

<table>
<tr>
<td width="50%" valign="top"><img src="docs/images/wled-target.png" alt="The Connection view of a WLED target on the Lights tab: name, type, address, brightness"><br><sub>A WLED target (found by name or IP, set up from the page)</sub></td>
<td width="50%" valign="top"><img src="docs/images/govee-target.png" alt="A Govee light as a target: IP address, segments"><br><sub>A Govee light as a target, followed per segment</sub></td>
</tr>
<tr>
<td width="50%" valign="top"><img src="docs/images/look-and-tv-off.png" alt="The Look tab: sliders, the settings check and the When the TV is off settings"><br><sub>The Look sliders and what happens when the TV is off</sub></td>
<td width="50%" valign="top"><img src="docs/images/firmware-updates.png" alt="Firmware updates over Wi-Fi with an update password"><br><sub>Firmware updates over Wi-Fi, behind a password</sub></td>
</tr>
<tr>
<td width="50%" valign="top"><img src="docs/images/lights-layout.png" alt="The Layout view of the Lights tab: the steps to describe where the LEDs are, and the live picture map beside them"><br><sub>Layout: say where the LEDs are; the picture map beside it follows every change</sub></td>
<td width="50%" valign="top"><img src="docs/images/phone-lights.png" alt="The Layout view on a phone, with the bar of sections at the top" width="260"><br><sub>The same page on a phone: the bar of sections stays at the top, one section at a time</sub></td>
</tr>
</table>

The pictures are regenerated from the real page with `node tools/make_screenshots.js` (see *Building and testing*).

> **Unofficial.** This project is not affiliated with or endorsed by FancyLEDs, Tuya, WLED, Govee, Home Assistant, M5Stack or Espressif; their names and trademarks belong to
> their owners ([THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)). It was developed against a
> FancyLEDs "3 Port 2.1 Fancy Sync Box" (FSB3P2.1) by observing traffic on the author's own network; other models or
> firmware may differ ([protocol notes](docs/PROTOCOL.md)).

## Tested with

Developed and tested on this hardware. Reports that something else works (or does not) are very welcome, see [CONTRIBUTING.md](CONTRIBUTING.md).

| | |
|---|---|
| Sync Box | FancyLEDs "3 Port 2.1 Fancy Sync Box" (**FSB3P2.1**), firmware main 3.1.0. Other models or firmware may send something different |
| Board | **M5Stack AtomS3 Lite** (ESP32-S3, 8 MB flash). Another ESP32-S3 board with 8 MB would need its LED and button pins changed in the source; none has been tried |
| WLED | strips of 210 and 266 LEDs, streamed over DDP (realtime UDP, switched on in WLED by default) |
| Govee lights | **H61C3** (RGBIC neon rope, 42 segments) and **H61B5** (RGBIC strip, 50 segments), over the LAN API ([docs/GOVEE.md](docs/GOVEE.md)) |
| Setup page | the automated tests run it in headless Edge and Chrome; phone browsers are not part of the automated tests |

## What you need

* A **Sync Box** (powered and set to its normal screen-sync mode) and a **WLED** device with LEDs, on the **same network**
  (same Wi-Fi, same subnet/VLAN as the box: it talks by broadcast).
* An **M5Stack AtomS3 Lite** and a USB-C cable.
* A computer with [espflash](https://github.com/esp-rs/espflash/releases) once, to put the firmware on the board.

## Quick start

1. **Install.** From this repository's [Releases page](https://github.com/koldhazeeee/fancy2wled/releases) download
   `fancy2wled-atoms3-<version>-install.bin`, plug the AtomS3 Lite into USB and run (with the version filled in):
   ```
   espflash write-bin 0x0 fancy2wled-atoms3-<version>-install.bin
   ```
   **This erases every setting on the board**, so it is for a new board only. A board that is already set up is [updated](#updating) instead ([details](docs/OTA.md)).
2. **Join its Wi-Fi.** The LED blinks purple. On your phone connect to **`Fancy2WLED-Setup`**; the setup page opens by
   itself (otherwise browse to `http://192.168.5.5`). Choose your Wi-Fi, enter the password. The board restarts and joins it.
3. **Open the setup page.** From any device on that network: **`http://fancy2wled.local`** (or the IP your router shows).
4. **WLED:** open the **Lights** tab (*Connection*), press **Find** (or type its address), then **Check this WLED**. The picker at the top
   chooses which target you are editing; press **Add target** for each further strip or WLED (up to four) and give it a name.
5. **Layout** (the *Layout* view of the **Lights** tab, for the target you picked; the **Picture map** beside it shows which part of the screen each target will follow): say *where* they are (above the TV, below it, left, right, or all the way around), how long the run is (first LED +
   number of LEDs; e.g. the first 210 LEDs of the strip: first LED 0, length 210) and which part of the run covers the TV (e.g. LEDs
   83 to 163). Above the TV uses the *top* of the picture's colour map, below uses the *bottom*, left/right use that edge. Not sure
   where things are? Press **Find my LEDs** and drag the slider: a block of white LEDs lights up wherever you put it, with buttons to use
   that spot as the start or end of the run or of the TV. Whenever you change the run or the TV part, a few **red** LEDs light up on
   the strip where the TV starts and ends and a few **blue** ones where the run starts and ends (for about 8 seconds, or press
   *Show markers on the LEDs*), so you can see exactly which LEDs you are choosing. To check that the strip is centred on the TV, press
   *Show the middle of the TV*: one **green** LED lights at the exact middle of the TV part (two when it has an even number of LEDs),
   and it should sit in the middle of the screen. The first and last LED of the TV part should line up with the left and right edge of the *picture* (the lit
   screen, not the outside of the frame): the outermost of the three red LEDs at each end marks that edge.
6. **Check it:** press **Start rainbow test**: red shows at the TV's left edge through to violet at its right edge on the target you are
   editing, and every change (the +1/+10 buttons, *slide the TV part along the run*, LED numbers, where the LEDs are, look) updates
   live without being saved. Press **Save** when it looks right (stopping the test without saving discards the changes).
7. **Lock it to your Sync Box.** In the status card at the top press **Only accept this box**. Without it any device on your network can send the relay colours (the frame
   format is public). If your router later gives the box a new address, the page says so and offers to follow it; a fixed address for the box in your router avoids that.
   And never expose the relay to the internet: see [SECURITY.md](SECURITY.md).

The LED turns **green** while it is relaying. That is it: your WLED now follows the picture.

### What the board's LED means

| Colour | Meaning |
|---|---|
| purple, blinking | setup access point (waiting for you to pick a Wi-Fi) |
| blue, blinking | joining Wi-Fi |
| blue | connected, waiting for the Sync Box |
| yellow | WLED not set up yet |
| violet | sync paused (button, setup page or Home Assistant) |
| green | relaying |
| white | finding LEDs, showing markers or the test pattern |
| red, blinking | the Sync Box is sending, but its frames cannot be read |

The board's button: **tap it** to turn the sync on / off (the LED flashes green for on, violet for off; paused shows steady violet).
**Hold it for 8 seconds** to factory-reset the board (Wi-Fi and settings; the LED blinks red after 3 s, and letting go before 8 s cancels).

## Updating

From 0.7.0 the board can fetch the update itself: **Device** tab, *Firmware updates*, **Check for updates**, then **Update to ...** with your update
password ([how it is checked](docs/OTA.md)). A tick box makes it look every 12 hours; nothing is fetched from the internet otherwise.

To upload a file instead: **Device** tab, *Firmware updates*: set an **update password** if you have not (8 to 64 characters), tick *Allow firmware updates over
Wi-Fi*, choose `fancy2wled-atoms3-<version>.bin` from the [Releases page](https://github.com/koldhazeeee/fancy2wled/releases) (**not** the `-install.bin`
one) and press **Update firmware**. Your settings are kept. A new firmware has to run for 45 seconds before the board keeps it; if it restarts before that,
the previous one comes back by itself. `SHA256SUMS.txt` on the release has the checksums.

**Coming from 0.5.4 or earlier (the C++ firmware):** update the same way. Three things change:

* **The phone-camera calibration is gone.** A layout you already calibrated is kept and keeps working, but it cannot be measured again.
* **PlatformIO no longer builds or pushes the firmware** (`pio run -e atoms3-ota` stops working). Update from the setup page.
* **Scripts that search for lights or ask a device something** must send the header `X-Fwb-Page: 1` (see [Security](#security)).

To go back, upload the 0.5.4 file the same way.

## Home Assistant

Turn on **Home Assistant (MQTT)** on the setup page and the board appears in Home Assistant by itself as a *Fancy2WLED* device: a **Sync**
light (on/off pauses the sync, the brightness slider is the brightness), status sensors (Sync Box connected, WLED reachable, state, frame rate, Wi-Fi signal), the Look settings as number entities,
a light (on/off and brightness) for each target, and rainbow-test / restart buttons. The board connects *out* to your MQTT broker, so a firewall only needs to allow **board -> broker
(TCP 1883)**. Details, entity list, topics and troubleshooting: [docs/HOME_ASSISTANT.md](docs/HOME_ASSISTANT.md).

## Back up, or move to another board

At the bottom of the setup page, **Export config** downloads `fancy2wled-config.json` with all your targets (WLED addresses, runs, layouts, any stored
calibration), Look settings and MQTT settings. To move to a new board: install the firmware on it, join its setup Wi-Fi and enter your Wi-Fi details as
usual, then open the setup page and press **Import config**. The page shows a summary and asks before it replaces anything.

* The **Wi-Fi name and password are never in the file**, so it is safe to keep; a new board always joins Wi-Fi first.
* The **MQTT password** is only included if you tick the box before exporting (then treat the file like a password). Without it, type the
  password again in the MQTT card after importing.
* An import is all or nothing: a file that is not a Fancy2WLED config, comes from a newer version, or has an invalid value is refused
  with a message and nothing on the board changes.
* The file is plain JSON (`format`, `version`, `config`, optional `table`), so you can also keep it in version control or edit it.

## What the Sync Box sends

The box broadcasts **24 colours**, about 14 times a second, and nothing else. It does not send the picture. This was measured with `tools/sync_probe`, which shows
known pictures to a box (a laptop's HDMI into its input) and records what it broadcasts; the numbers are in [docs/PROTOCOL.md](docs/PROTOCOL.md) and [docs/LATENCY.md](docs/LATENCY.md).

* **Each zone is an exact average over one window of the picture, and the windows are not an even grid.** The zones are numbered `row * 6 + col` (0-5 along the top),
  but on a 1920 x 1080 picture they look at:
  * the top row (0-5) and the bottom row (18-23): a band 60 px high at the screen edge, as six windows 300 px wide (x 0-300, 300-600, 600-900, 960-1260, 1260-1560, 1560-1860);
  * the two middle rows: windows 240 px high (y 240-480 and 540-780), with the left and right zones (6, 12, 11, 17) only 60 px strips at the screen edge;
  * everything in between is never sent, so something bright in a gap does not change the lights until it reaches a window. The picture map draws exactly this.
* **The box smooths in time.** Its app's *Speed of Diffusion* sets how far each packet moves towards the new picture: at the default 40 % a change takes about 0.4 s to
  arrive; at **100 % it does not smooth at all**. The app's diffusion mode and its brightness slider change nothing in the broadcast.
* **The box lowers the levels.** It subtracts about 26-28 from every colour value and does not expand limited-range video: white 255 arrives as about 227 (209 for
  limited-range video such as a console or streaming stick), and the darkest 30 or so levels arrive as 0. Hue and saturation are kept. *Box levels* (Look) can
  give the offset back (and stretch limited-range video); by default the relay copies the box as it is.
* **So the limit is 24 numbers.** No software can rebuild the full picture from them, and the box throws the rest away before it broadcasts. What the relay can do is
  place those 24 values accurately along each edge (it does, using the measured windows), take the box's smoothing out, and smooth movement itself. Lighting from the real image
  would need a different source, such as an HDMI splitter feeding a capture card.

## Settings

| Setting | Meaning |
|---|---|
| WLED address | IP or `name.local` of your WLED (a pasted `http://wled-ceiling.local/` is cleaned up). **Prefer the name** (set it in WLED under Config > WiFi Setup > mDNS address): the board looks it up again every minute, so a WLED that gets a new IP from your router is found again on its own. The page shows which address the name points to. The *Find* button fills in the name. |
| Only accept this box | the status card shows the Sync Box's address ("box at ..."). **Only accept this box** locks the relay to it, so no other device on your network can drive the lights; **Accept any box** undoes it (`box.host` in the config: an IP address, or empty for anyone; a name, `0.0.0.0` or a typo is refused, because it would silently switch the lock off). If your router gives the box a new address the relay stops hearing it, so the page then says frames from another address are being ignored and offers *Use <address>*; a reservation for the box in your router avoids that |
| Presets | (Look) not a setting: *Quick*, *Smooth*, *Calm* and *Defaults* fill in the timing and dark-scene settings from the measured figures in [docs/LATENCY.md](docs/LATENCY.md) (never Box speed, brightness or colour); nothing is kept until Save. Double-click the name of a setting to put just that one back to its default. **Preview on the lights** sends your Look changes to the lights as you make them, against the real picture, and **Hold to compare** shows the saved look while you hold it; untick it or leave the page without saving and the lights go back to the saved look |
| Settings check | not a setting: a note at the top of the Look tab (the tab shows how many notes there are) that checks the Look settings and each target as you edit (nothing is changed for you). **Fix** = something wrong or pointless (a boost at box speed 100, a TV part outside the run, two targets over the same LEDs of one WLED), **Tip** = something that could be better (the box left at speed 40, no TV part set, motion steps, a *Box speed* that differs from what the relay measures from the box) |
| Picture map | (Lights, Layout) not a setting (apart from a tick box for the live colours, remembered in your browser): the 24 zones drawn where the box really looks; each zone shows the colour the box is sending right now (`GET /api/zones`, twice a second while the map is on screen, once a second otherwise because the picture in the page's top bar shows the same colours), zones no target follows are faded, and each target is a bar in its colour under the zones it follows, shaded by how many of its LEDs use each zone. It follows unsaved edits (the board does the counting with the same code that drives the lights; `POST /api/usage`). **Click a zone** to light the LEDs that follow it in white on your WLED strips for 8 seconds (click again to switch it off; `POST /api/zonemark`; Govee lights are left alone) |
| What the lights show now | (Lights, Layout, under the picture map) not a setting: one strip per target with the colours it is showing at this moment, after every Look and per-target setting (blur, zone edges, vivid blending, the dark-scenes stage, fades), up to 120 colours wide (`GET /api/leds`), refreshed with the live colours. A target that is not being streamed to says so |
| When the TV is off | what to do when the picture has been completely black for the chosen number of seconds (3-600, default 15): **hand the WLEDs back** as they were before sync started (default), **switch them off**, or do nothing (the *TV on* sensor still works). They return with the first frame that has any colour. A long black screen counts as "TV off" too, so raise the delay if that bothers you. Inferred from the picture, not a signal from the box: see [PROTOCOL.md](docs/PROTOCOL.md) |
| Fade in and out | 0 = off (default) .. 2 s: before the lights are handed back (TV off, sync paused, the Sync Box gone quiet) they fade to black over this time, and when the picture comes back they fade in from black, instead of switching at once. Not when a firmware update starts |
| Firmware updates | off until an **update password** (8-64 characters) is set; then tick *Allow firmware updates over Wi-Fi* and upload the new firmware file here ([Updating](#updating)). Changing the password needs the current one; a config file cannot set it |
| Target type | **WLED** (a strip running WLED, streamed over DDP) or **Govee light** (LAN control; streamed per segment, 1-60 segments, addressed by IP; see [docs/GOVEE.md](docs/GOVEE.md)) |
| Zone edges (per target) | **smooth** (0, the default for a WLED) blends neighbouring zones along the strip; **sharp** (100, the default for a Govee light) gives each zone its own block of LEDs with a hard edge, like the Sync Box's own strip, so unlike colours do not blend into grey or brown in between. In between squeezes the change into a narrower band. Not used for a calibrated layout. The picture map shows the effect as you move the slider |
| Blur along the strip (per target) | 0 = off (default) up to 20 LEDs: each LED along the picture part of the strip is averaged with its neighbours (three box averages, close to a Gaussian with sigma = half the setting), so blocks of one zone become a soft blob. With *Motion smoothing* it makes a moving object slide along the strip. |
| Vivid blending (per target) | blends neighbouring zones **along the colour wheel** (red, orange, yellow, green) instead of mixing them in RGB, which turns unlike colours into a dull grey or brown in between (red and green half and half is a dark yellow in RGB, a bright one when vivid). With smooth zone edges on a long strip every LED gets its own vivid colour. On by default for a Govee light, off for a WLED. Costs almost nothing (one colour conversion per LED per frame) |
| Colour saturation (per target) | 50-200 %, on top of the shared Look saturation: for a light whose colours come out pale (a diffused neon rope, for example) without changing your other targets |
| Targets | up to four runs of LEDs, each on a WLED of its own or sharing one. Each has a name, an on/off switch, its WLED, its run, where it is (which edge of the picture it follows) and a brightness trim. The Look settings below are shared |
| Where the LEDs are | above the TV (uses the top row of the picture's colour map), below it (bottom row), left or right of it (that column), all the way around it, a stored calibration, or **one colour for the whole light** (a lamp or a bulb: the *average* of the picture weighed by the size of each zone's window, its *dominant* colour, its *ambient* tone without the highlights, or its *lightest* part, from the whole picture or one edge) |
| First LED / length of the run | the part of the WLED strip that belongs to the TV lighting (the rest is left alone) |
| The part that covers the TV | the strip's own LED numbers where the TV starts and ends along a straight run. Along it the colours follow the picture exactly; before and after it they fade smoothly |
| Switch WLED on while relaying | WLED shows nothing while it is off |
| Set WLED brightness | WLED's own master brightness (the relay's colours are scaled by it); -1 leaves it alone |
| Put WLED back how it was | when the box goes quiet, restore WLED's previous on/off + brightness |
| Layout | a straight line, around the TV, or a calibration stored by the earlier phone-camera feature |
| How the lights move | (Look, Timing) not a setting of its own: picks one of three ways and shows only its sliders. *Follow the box* (Smoothing over time, Reaction boost), *Motion smoothing* (slide from picture to picture), *Adaptive* (calm when still, quick on big changes). It is worked out from the values below (Motion smoothing above 0, then Adaptive smoothing above 0, otherwise following the box) |
| Colour temperature / vibrance | Shared, off by default. *Colour temperature* (-100 warm .. +50 cool) moves the white point between about 3250 K and 9200 K, without making any channel brighter (nothing clips). *Vibrance* (-100 .. 100) makes dull colours stronger (or weaker) and leaves strong ones nearly alone, keeping the brightness |
| Blend in linear light (per target, experimental) | Off by default. Mixes neighbouring zones and the blur the way light adds up (gamma 2.2), so the LEDs between two colours keep their brightness instead of dipping (red next to green meets in a yellow of about 186 instead of 127). Not used with vivid blending. Whether it looks better depends on the strip and the room: try it with *Preview on the lights* |
| White balance (per target) | Red, green and blue gains (50-150 %, default 100) for a light whose white looks bluer or redder than your others |
| Box levels | **As sent** (default) copies the box. **Give the offset back** adds the 26-28 the box takes off every lit colour (it follows *Box speed*), so white is white again; what the box cut to black stays black, so a scene fading in from black starts at about 11 % (a *Black cut-off* of 2-4 hides that). **Stretch video** also expands limited-range video (16-235) to full, for a source that sends it |
| Brightness / gamma / saturation | 1.0 = copy the box exactly. The box lowers every colour value by about 26-28, so white arrives as about 227 (209 for limited-range video); raise brightness if you want full white |
| Smoothing over time | 0 = instant, 0.9 = slow fades (the box itself already smooths: a change takes about 0.4 s to arrive at its default speed, none at 100 %) |
| Box speed | The box app's *Speed of Diffusion* (default 40 %): enter the same number here. **Better: set the box's speed to 100 %**, then it does not smooth at all and the lights follow the real picture. The page also shows the speed the relay *measures* from the box's picture changes and the Settings check warns when it differs from your number (advice only). See [docs/LATENCY.md](docs/LATENCY.md) |
| Reaction boost | 0 = follow the box exactly (default), 100 = undo the box's own smoothing so the lights react as fast as the picture (needs *Box speed* below 100). Try 50-70. See [docs/LATENCY.md](docs/LATENCY.md) |
| Motion smoothing | 0 = off (default). The box sends a new picture only about every 100 ms; this slides the lights from one picture to the next instead of jumping, shown that share of one picture interval late (100 = one interval, about 100 ms), so movement looks continuous. Replaces *Smoothing over time* and *Reaction boost* while on. About 2.7 times smoother than the default on recorded video; against the default smoothing the delay is similar, but against *Reaction boost* the lights react about 60 ms later, so lower it if you care more about speed than smoothness. See [docs/LATENCY.md](docs/LATENCY.md) |
| Output rate | 30 (default), 45 or 60 frames a second while the lights are moving (a still picture sends nothing new). Higher makes Motion smoothing and fades step more finely; it does not change how quick Smoothing over time is. A Govee light takes at most about 12 a second, and a WLED cannot show more than its own refresh rate (the Settings check says when a WLED reports less than you chose) |
| Adaptive smoothing | 0 = off (default) .. 100: smooths small changes and lets big ones through, so a still or slowly drifting picture stays calm while a cut or a flash reaches the lights at once. Higher is calmer; small changes then take longer (at 50 a change of 20 levels is half way after about 0.12 s, a jump from black to white after no extra delay). Replaces *Smoothing over time* while on; *Motion smoothing* wins when both are on. Figures: [docs/LATENCY.md](docs/LATENCY.md) |
| Limit flashes | 0 = off (default) .. 100: no part of the lights may get brighter or darker faster than this, so explosions, strobes and lightning do not flash the room (easier on the eyes, and for anyone sensitive to flashing light). The number is how long a change from black to full white must take at least, in hundredths of a second (50 = 0.5 s; measured on the board: 0.37 s for black to the box's white, against 0.05 s without). Works on top of every timing setting, so it also slows cuts |
| Snap on scene cuts | Off by default. When half the picture or more jumps at once (a scene cut, a flash), the lights show it straight away instead of smoothing into it, with any timing setting; smooth movement stays smooth. With Motion smoothing 100 a cut arrives in about 17 ms instead of 54. Works best with the box at Speed of Diffusion 100 % (a slower box spreads a cut over several packets) |
| Smooth beyond the TV | LEDs lined up with the TV follow the picture exactly; LEDs past its edges hold the colour of the corner zone at their end of the strip (for a ceiling strip: the top-left zone on the left, the top-right zone on the right), so a colour elsewhere on screen never reaches them. This setting only softens the hand-over right next to the TV's edge 100% = the whole tail, 0 = repeat the edge colour |
| Black cut-off | 0 = off (default), 1 to 10: an LED whose brightest colour is below this many levels (of 255, as sent to the lights, after Brightness and the target's own trim and saturation) goes completely dark, so dark noise in the picture stays black instead of shimmering. Once dark it needs one level more to light again |
| Hold steady | 0 = off (default), 0.5 to 8 levels: a colour keeps its value until the picture has moved it by more than this, which stops a steady scene from flickering by one level. 1 to 3 is plenty; a higher value makes slow fades go in visible steps. A fade to black still reaches black |
| Dither | Off by default. While the colours are moving, the rounding error is carried to the next frame, so slow fades and dark scenes show the steps between whole levels by flickering between the two neighbours instead of sticking to one (needs Hold steady below 1). A still picture is shown exactly |

## Troubleshooting

**"Sync Box: frames not understood" (red), or the LED blinks red.** Data is arriving from the box but none of it can be read: its firmware probably changed
what it sends. Press **Download diagnostics** on the setup page and attach the file to an issue. What to do before and after a box update, and how to compare
captures: [docs/RESILIENCE.md](docs/RESILIENCE.md).

**The lights lag behind the picture.** Most of that delay is the Sync Box smoothing its own colours, then the Wi-Fi network delivering
its broadcast in bursts. **Best fix: set the box's *Speed of Diffusion* to 100 % in its app** and *Box speed* to 100 on the setup page (Look): the box then sends the real
picture and *Motion smoothing* can do the smoothing in one place. If you keep the box slower, set *Box speed* to its number and turn up **Reaction boost**. See
[docs/LATENCY.md](docs/LATENCY.md) for where the time goes, what to change on your network, and how to measure it (`tools/latency_test.py`).

**"Sync Box: nothing yet".** The box broadcasts to the local subnet. The relay must be on the same Wi-Fi *and* the same
subnet/VLAN. Broadcasts do not cross routers, and some access points / "client isolation" / "multicast-to-unicast" settings
drop them. On a newer box, **Wi-Fi UDP** must be on in its app (without it the box broadcasts nothing). Test with another computer on the same Wi-Fi: `python tools/sim_box.py --target <relay IP>` sends fake frames
straight to the relay so you can tell a network problem from a box problem.

**WLED does not change.** In WLED: *Config -> Sync Interfaces -> Receive UDP realtime* must be on (it is by default; DDP
needs it). Make sure no other software is streaming to the same WLED. Check **Check this WLED** shows the right LED count.

**Colours look different from the TV.** That is the box: its output is strongly non-linear (dark scenes go fully black,
white tops out near 200/255, green is yellowish). The relay copies it so your WLED matches what the box's own strip would
show. See [PROTOCOL.md](docs/PROTOCOL.md) and use the Look sliders to taste.

**The lights follow the wrong part of the picture (newer box).** A newer box looks at four windows per edge instead of six across: choose
**Box zones: Newer Sync Box** on the setup page (Status, next to *Mirror the picture left/right*). If left and right are swapped, tick *Mirror*. Keep the
box's own *LED Strip Position* at whatever makes its own strip correct, and its *Aspect* on *Auto* (see [PROTOCOL.md](docs/PROTOCOL.md)).

**The setup page says "Refused: open the relay by its IP address or fancy2wled.local".** The relay answers only under its own address or a home
network name, so that another website cannot reach it through your browser. Use `http://fancy2wled.local` or the IP your router shows.

**A new light or Wi-Fi search is refused right after an update.** Reload the setup page: a tab opened before the update is still the old page.

**A Govee light stays off while the strips follow the picture.** The relay asks it to switch on, and checks for a few seconds after the start. If it is
still off, its Wi-Fi is probably weak: pause and resume sync, and move it closer to an access point. See [docs/GOVEE.md](docs/GOVEE.md).

**Setup page says "Wi-Fi can only be changed from the setup access point".** Hold the button for 8 seconds to reset, then
join `Fancy2WLED-Setup` again.

## Security

**Never expose the relay to the internet.** It is built for a trusted home network: **all its traffic is in plain text and the setup page has no password unless you set one** (Device tab), the same as WLED
itself. In plain text are the setup page (HTTP), the Wi-Fi password typed during first setup (the board's own setup Wi-Fi is open while it waits), the firmware update
password and file, the MQTT login (plain MQTT), the commands to WLED and Govee, and the Sync Box's own broadcast (public format, obfuscated, not encrypted). Do not forward a
port to it, put it in a DMZ, or publish it with UPnP, a cloud tunnel or a public proxy. For access from outside the house use a VPN into your home network.

* **Lock it to your Sync Box** (*Only accept this box* on the setup page): otherwise any device on the network can send it colours.
* **Set a setup page password** (Device tab) if others share your network: every change then asks for it once per browser tab. It crosses the network in plain text, so it keeps people on your network from changing things, not from listening. Tools that change settings (`tools/output_fingerprint.py`, `tools/latency_test.py`) send it from the environment variable `FANCY2WLED_PAGE_PASSWORD`.
* **Keep over-the-air updates off** unless you are updating (they are off until you set an update password), and use a password you use nowhere else.
* The setup access point is open while it is waiting for Wi-Fi details (it disappears once configured), so do the first setup yourself and quickly.
* Another website cannot use your browser to reach the relay: a change must be sent as `application/json` and come from the relay's own page, the relay
  answers only under its IP address or a home network name, and the searches and questions to devices (`/api/wifi/scan`, `/api/wled/discover`,
  `/api/wled/info`, `/api/govee/discover`, `/api/govee/info`) need the header `X-Fwb-Page`, which the setup page sends.

The full list, what is in scope, and how to report a vulnerability privately: [SECURITY.md](SECURITY.md).

## Building and testing

The firmware is Rust: the logic in `crates/` is built and tested on any computer, and only `firmware/` needs the board's own compiler.

```
cargo test --workspace                        # unit tests
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p fwb-host                         # the relay on this computer (setup page on http://127.0.0.1:8080)
cargo run -p fwb-e2e -- 127.0.0.1:8080        # black-box test against it, or against a board (give its address)
node test/test_pages.js                       # the setup page in headless Edge/Chrome against test/mock_device.js
node test/test_lint.js                        # sources must be plain ASCII, LF, no BOM, and hold no real device addresses
python test/test_capture_tools.py             # the capture / firmware-change tools
python test/test_package_firmware.py          # the checks on the release files
python test/test_smoothness.py                # the timing figures in docs/LATENCY.md
python test/test_sync_probe.py                # the Sync Box probe's analysis against a simulated box
```

The end-to-end test streams to stand-in lights on your computer, one of them on port 80 (on Linux, allow that first:
`sudo sysctl -w net.ipv4.ip_unprivileged_port_start=80`). On a board it also changes the board's settings, restarts it, and puts the settings back.

**The firmware.** On Windows, install the Visual Studio Build Tools (C++ workload), Python, then `espup install --targets esp32s3 --std`,
`cargo install ldproxy` and `cargo install espflash`, and run:

```
powershell -ExecutionPolicy Bypass -File firmware\build.ps1
```

It writes the two release files to `firmware/out/`. It builds in `C:\fwb-target` unless `CARGO_TARGET_DIR` says otherwise, because ESP-IDF does not work
below a path with spaces or a long one. `.github/workflows/ci.yml` has the same steps for Linux. The versions used are in
[docs/rust-port/PLAN.md](docs/rust-port/PLAN.md).

**Rules.** `unsafe` is forbidden under `crates/`, Clippy's `pedantic` set is an error, and so are `unwrap`, `expect`, `panic!` and slice indexing outside
tests. The lint also catches real device addresses (private IPs and MACs that are not a documented example) before they reach the history; to run it
before every commit, install the hook once with `cp tools/git-hooks/pre-commit .git/hooks/pre-commit`. Keep a line for each release in
[CHANGELOG.md](CHANGELOG.md).

`node test/mock_device.js` serves the web UI against a fake relay so you can work on it without hardware. `node tools/make_screenshots.js` regenerates
the pictures in `docs/images` from the real page running against that fake relay, with made-up sample data.

**Releases.** Set the version in `Cargo.toml` and `firmware/Cargo.toml`, give it a section in `CHANGELOG.md`, commit, then
`git tag v<version> && git push origin v<version>`. The `release` workflow runs all of CI and makes a **draft** release with the files that run built:
`fancy2wled-atoms3-<version>.bin` (update), `fancy2wled-atoms3-<version>-install.bin` (first install over USB), `update.json` and `SHA256SUMS.txt`.
Then sign it and publish it, on your own computer (needs git and the GitHub CLI, and the tag you pushed). The tool fetches what the workflow built from
the tagged commit and signs nothing if the draft's files differ:

```
cargo +esp run --manifest-path release-tool/Cargo.toml -- sign v<version>
```

The key is made once with `... -- keygen`, which writes the public half to `crates/fwb-app/release-key.pub` (commit it) and the private half, encrypted
with your passphrase, to `.fancy2wled/release-key.pem` in your home folder. **Back up that file and remember the passphrase**: without them no board can
be sent another update from the internet. (On Linux or macOS, leave out `+esp`.)

## How it works

* `crates/fwb-core` - frame decoding, zone to LED mapping, colour and timing, DDP and Govee packets. No I/O, so it is tested on a PC.
* `crates/fwb-app` - settings, the web API, the relay (every target's stream, the LED finder, markers, test pattern), Home Assistant. It reaches the
  board through a few small interfaces.
* `crates/fwb-host` - runs `fwb-app` on a PC. `crates/fwb-e2e` - the black-box test.
* `firmware/` - the ESP32-S3 side: Wi-Fi and the setup network, sockets, web server, flash settings, updates, LED and button. The relay has one
  processor core to itself.
* `web/` - the setup page, compressed and built into the firmware.
* `tools/` - a Sync Box simulator, `check_mqtt.py` (checks the MQTT discovery), `latency_test.py` (how fast the output follows a step),
  `capture_frames.py` and `check_capture.py` (record the box's broadcast and compare, see [docs/RESILIENCE.md](docs/RESILIENCE.md)), `soak_log.py`
  (a day-long stability test of a board), and `sync_probe/` (shows known pictures on a laptop whose HDMI feeds the box and records what the box
  broadcasts: `python tools/sync_probe/probe.py --yes`; its flicker tests flash the whole screen at up to 30 Hz, leave them out with `--no-flash`).

The earlier C++ firmware is at the `v0.5.4` tag.

## Contributing, security, licence

* Bug reports, hardware reports and pull requests: [CONTRIBUTING.md](CONTRIBUTING.md). What changed in each release: [CHANGELOG.md](CHANGELOG.md).
* A security problem: [SECURITY.md](SECURITY.md) (please report it privately, not in a public issue).
* Licence: MIT, see [LICENSE](LICENSE). The firmware also contains ESP-IDF with Espressif's mDNS and MQTT components (Apache-2.0) and Rust libraries under
  MIT, Apache-2.0 and similar licences: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), with the texts in
  [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).
