// Portable core of Fancy2WLED (Sync Box -> WLED): frame decoding, zone->LED mapping, DDP packets.
// No Arduino / ESP-IDF dependencies, so it also builds and is tested on a PC (see test/).
#pragma once
#include <stddef.h>
#include <stdint.h>

namespace fwb {

constexpr int kZones = 24;      // 6 columns x 4 rows, zone = row * 6 + col (row 0 = top, col 0 = left)
constexpr uint16_t kBoxPort = 19875;
constexpr int kMaxLeds = 1000;  // per-LED table size limit

// ---- firmware updates (OTA) -----------------------------------------------
// What an uploaded file has to look like before the board starts writing it to flash. An ESP32 app image starts with a header
// (offset 0: magic 0xE9, 12: the chip id as 16 bits little endian) followed by the first segment, which begins with the app descriptor
// (offset 32: magic 0xABCD5432). A bootloader, a partition table, a merged image or a text file fail one of these checks.
enum ImageCheck { kImageOk = 0, kImageTooShort, kImageBadMagic, kImageWrongChip, kImageNoDescriptor };
constexpr uint16_t kChipEsp32S3 = 9;
constexpr size_t kImageHeadBytes = 112;                         // how much of the file checkAppImage() needs
ImageCheck checkAppImage(const uint8_t* head, size_t len, uint16_t chip);
const char* imageCheckMessage(ImageCheck c);

// Every Fancy2WLED image contains this text (it is the pattern the update scans the whole upload for), so an image of some other
// firmware for the same chip (WLED, a different project) is refused before it replaces this one.
extern const char kImageMark[];
struct MarkScanner { size_t matched = 0; bool found = false; };
void markScan(MarkScanner& s, const uint8_t* data, size_t n);  // feed the upload chunk by chunk, in order

bool validUpdatePassword(const char* pw);                       // 8 to 64 printable ASCII characters (letters, digits, symbols, spaces)
bool secureEquals(const char* a, const char* b);                // the time taken does not depend on where the first difference is

// ---- WLED address ---------------------------------------------------------
// Cleans up what was typed or pasted into the "WLED address" box so that "  HTTP://Wled-Ceiling.local/ " becomes "wled-ceiling.local":
// leading / trailing spaces, an "http://" or "https://" in front, everything from the first '/', '?' or '#', a ":80" port, trailing dots,
// upper case. Writes at most cap-1 characters and a terminator. Returns the length, or -1 when it does not fit (or the input is null).
int normalizeHost(const char* in, char* out, int cap);

// A dotted IPv4 address and nothing else: four numbers 0..255 separated by single dots, no spaces, no names, no leading zeros ("010" would be read as octal
// by some programs). Writes the four bytes to out (may be null).
bool parseIpv4(const char* s, uint8_t out[4]);
// An address the Sync Box could send from (the setup page's "only accept this box"): a valid IPv4 address that is a single device, so not 0.0.0.0 (which the
// relay reads as "accept anyone"), not loopback (127.x), not multicast / reserved (224 and up).
bool validSenderAddress(const char* s);

// Why the ESP32 last restarted: the ESP-IDF reset reason code (esp_reset_reason()) in words, and whether it points at a problem (a crash, a watchdog, a brownout)
// rather than a normal start or restart. The setup page and the diagnostics file show it.
const char* resetReasonName(int code);
bool resetReasonUnexpected(int code);

// ---- Sync Box frame -------------------------------------------------------
// Decodes one UDP payload. On success returns true and fills zones[24][3] (r,g,b).
// Frame: 55 AA 5A n 00 b5 b6 b7 | KEY (len-83 bytes) | DATA (75 bytes), plaintext = DATA xor KEY = 06 04 06 + 24 x RGB,
// where the key's last byte is taken from b7 (newer boxes send a copy of it with the lowest bit flipped; see docs/PROTOCOL.md).
bool decodeFrame(const uint8_t* data, size_t len, uint8_t zones[kZones][3]);

// What a datagram on the Sync Box port is, for telling "the box is silent" from "the box changed what it sends":
//   kFrameOk         decodes: the colours are in zones
//   kFrameNewLayout  has the Sync Box framing (magic bytes, and the length byte matching the size) but the payload is not one we can read:
//                    a box firmware that changed the payload (a new marker, more zones, a new key scheme)
//   kFrameUnreadable anything else (other data on that port, a changed header, a damaged datagram)
// Header byte 5 is a checksum (167 + the sum of every byte except bytes 3 and 5, mod 256); decodeFrame does not check it so a
// changed checksum cannot break the relay, but it is reported: a valid checksum on a frame we cannot read means "same protocol, new payload".
enum FrameClass { kFrameOk = 0, kFrameNewLayout = 1, kFrameUnreadable = 2 };
struct FrameInfo {
  bool checksumOk = false;
  bool headKnown = false;    // head is valid (the size is one of the known 86-93 so the key length is known)
  uint8_t head[3] = {0, 0, 0};   // the first 3 payload bytes after undoing the key: 06 04 06 on every box seen so far
};
bool frameChecksumOk(const uint8_t* data, size_t len);
FrameClass classifyFrame(const uint8_t* data, size_t len, uint8_t zones[kZones][3], FrameInfo* info);
// Swaps the picture's left and right (column c <-> 5 - c in every row), for a box whose zones come mirrored (setting box.mirror).
void mirrorZones(uint8_t zones[kZones][3]);

// ---- Govee lights (LAN API) -------------------------------------------------
// A Govee light with LAN control switched on takes JSON over UDP on port 4003. The "razer" streaming mode takes one colour per segment and
// stretches them evenly over the whole light (checked on an H61C3: 5, 10 and 20 entries all covered the full length, entry 0 at its right
// end). These build the complete UDP payloads; tools/reference/govee.py is the independent reference they are tested against.
constexpr int kGoveeMaxSegments = 60;
constexpr uint16_t kGoveeScanPort = 4001, kGoveeReplyPort = 4002, kGoveeControlPort = 4003;
size_t base64Encode(const uint8_t* in, size_t n, char* out, size_t cap);          // NUL-terminated; returns the length, 0 if it does not fit
size_t goveeEnableJson(bool on, char* out, size_t cap);                           // streaming on / off
size_t goveeFrameJson(const uint8_t* rgb, int n, char* out, size_t cap);          // n colours (3 bytes each), 1..kGoveeMaxSegments; 0 if invalid or it does not fit

// ---- TV off ---------------------------------------------------------------
// The Sync Box sends no separate packet when the TV is switched off (checked on a real box: CEC power off and on, every port that could be
// heard). It keeps streaming at the normal rate, with all 24 zones exactly 0,0,0, and the colours come back with the first non-black frame.
// So "TV off" is inferred: the picture has been completely black for a while. Normal viewing does not do that (a 4 minute capture of real
// content had only 0.1-0.2 s blips), but a long black screen would, which is why the delay is a setting.
struct BlackTracker {
  bool black = false;          // the last frame was completely black
  uint32_t since = 0;          // millis() when the current run of black frames began
};
bool isBlackPicture(const uint8_t zones[kZones][3]);
void blackFrame(BlackTracker& t, const uint8_t zones[kZones][3], uint32_t nowMs);   // call for every frame that is read
void blackReset(BlackTracker& t);                                                   // the box went silent: nothing is known any more
bool tvIsOff(const BlackTracker& t, uint32_t nowMs, uint32_t delayMs);              // black for at least delayMs (wrap-safe)
uint32_t blackForMs(const BlackTracker& t, uint32_t nowMs);                         // how long it has been black (0 = not black)

// ---- zone -> LED mapping --------------------------------------------------
// Each LED blends two zones: colour = zone[a] * (1 - f/255) + zone[b] * (f/255).
// d says how far the LED is beyond the TV along its edge (0 = lined up with the TV): 0..255 = 0..kOutMax picture widths.
// LEDs beyond the TV show the colour of the zone at the end of the strip (see applyTable), so the TV-length part is exact and the rest
// of the strip is smooth instead of repeating the edge colour.
struct Entry {
  uint8_t a, b, f, d;
};
constexpr float kOutMax = 2.0f;     // picture widths represented by d = 255
constexpr int kMinOutQ = 19;        // smoothing never ramps faster than 0.15 picture widths (a strip hugging the TV is untouched)
constexpr float kDeadZone = 0.02f;  // overshoot (picture widths) ignored before a LED counts as beyond the TV
constexpr float kDefaultAspect = 9.0f / 16.0f;

// Where the box's zones look along each edge (see docs/PROTOCOL.md, "Where each zone looks"): the first box's six windows across, or the newer box's four
// per edge with the corner zones on the sides (setting box.layout). It is a process-wide choice that every table built afterwards uses (uvToEntry, tableLinear,
// tableLoop); the relay sets it before it rebuilds its tables.
enum BoxGeometry { kGeometryFirst = 0, kGeometryNewer = 1 };
void setBoxGeometry(int g);   // anything but kGeometryNewer means kGeometryFirst
int boxGeometry();

// Table entry for a LED at picture position (u, v): (0,0) top-left of the picture, (1,1) bottom-right,
// positions outside the picture are allowed and snap to the nearest picture edge. aspect = picture height / width.
// edgeHint: -1 = the nearest edge, otherwise force 0 top / 1 right / 2 bottom / 3 left (a straight run whose side is known).
Entry uvToEntry(float u, float v, float aspect = kDefaultAspect, int edgeHint = -1);

// A straight run of `count` LEDs along one side of the picture. edge: 0 top (ceiling: uses the top row of the colour map),
// 1 right, 2 bottom (uses the bottom row), 3 left. led0Right: LED 0 is at the right end of a top/bottom run (facing the TV), or
// at the bottom end of a left/right run. spanFirst/spanLast: LED indexes lined up with the TV's two ends along that side;
// pass spanFirst < 0 for "the whole run is as long as the TV".
void tableLinear(Entry* out, int count, bool led0Right, int spanFirst, int spanLast, int edge = 0);

// LEDs running around the four edges. startCorner: 0 top-left, 1 top-right, 2 bottom-right, 3 bottom-left.
// sides: {top,right,bottom,left} LED counts (must sum to count) or nullptr for automatic from the aspect ratio.
// Returns false if `sides` does not add up to `count`.
bool tableLoop(Entry* out, int count, int startCorner, bool counterClockwise, const int* sides, int shift,
               int aspectW, int aspectH);

// The two tails of a strip (the LEDs before / after the part lined up with the TV) show the colour of the zone at their end of
// the strip (a ceiling strip: the top-left zone on the left, the top-right zone on the right) and ease toward it, reaching it at
// the strip's own end when percent = 100. Only that zone counts, so a colour anywhere else on screen (another side of the
// picture, or even the middle of the same edge) never reaches the LEDs beyond the TV. Lengths are in d units; 0 = no smoothing.
struct SmoothInfo {
  int firstZero, lastZero;           // first / last LED with d == 0 (lined up with the TV); count / -1 when there is none
  int lenStart, lenEnd;              // ease length for the LEDs before firstZero / after lastZero
  uint32_t maskStart, maskEnd;       // the zone each tail eases toward (bit z = zone z); 0 = none (tail absent)
};
SmoothInfo smoothInfo(const Entry* table, int count, int percent);   // percent: 0 = off, 100 = reach the average at the strip end

// Temporal smoothing that does not depend on how often it runs. `smoothing` is the setting (0 = none .. 0.95 = very slow) and
// is the fraction of the remaining distance to the target that is left after one reference tick (refMs, e.g. 33 ms at 30 fps).
// Returns the fraction left after dtMs: cur = target + (cur - target) * smoothDecay(...). Applying it in many small steps gives
// the same result as one big step, so an extra frame in between ticks does not change how the lights feel.
float smoothDecay(float smoothing, float dtMs, float refMs);

// The Sync Box smooths its own output before broadcasting it: with its "Speed of Diffusion" set to s, every packet moves s of the way from the last
// one to the new colour (y = (1 - s) * previous y + s * target; at the default 40 % the packets of a change show 40, 64, 78, 87, 92 % ...). Measured with
// tools/sync_probe, which also showed that at 100 % the box does not smooth at all. That smoothing is most of the delay between the picture and the lights.
// Undoing it needs only the previous packet: after m packets of smoothing target = y + k * (y - previous y) with k = q^m / (1 - q^m), q = 1 - s
// (m = 1, s = 0.4: k = 0.6 / 0.4 = 1.5). `boost` blends between the box's own (smoothed) value (0) and the reconstructed target (1).
// speedPercent is the box's setting (10..100; 100 = nothing to undo); steps = how many smoothing steps lie between the two packets (see boxStepsForGap).
// The result is clamped to a valid colour. One case cannot be told from the stream: when the packet just before a change is lost, the first packet after
// it already holds two steps while looking like one, so that single frame overshoots (about 60 % of the change at boost 1; boost 0.6 halves it).
float leadBoost(float y, float yPrev, float boost, int speedPercent = 40, int steps = 1);
// The same in two steps, for a whole packet: the factor depends only on the settings and the gap, so it is worked out once (leadFactor) and each of the 72 channels
// then costs a multiply-add (leadApply). leadBoost(...) == leadApply(y, yPrev, leadFactor(...)).
float leadFactor(float boost, int speedPercent = 40, int steps = 1);
inline float leadApply(float y, float yPrev, float factor) {
  const float v = y + factor * (y - yPrev);
  return v < 0.f ? 0.f : (v > 255.f ? 255.f : v);
}
// Reaction boost that ignores a change of at most one level between two packets: the box rounds to whole levels, so such a change is mostly rounding, and
// boosting it turns near-black rounding into shimmer (measured on a newer box's dark video: 4.5 % less frame-to-frame roughness, no loss of accuracy).
// Used by the relay for every packet; leadApply / leadBoost are the plain versions (kept as they were).
inline float leadApplyQuiet(float y, float yPrev, float factor) {
  const float d = y - yPrev;
  return leadApply(y, (d <= 1.f && d >= -1.f) ? y : yPrev, factor);
}
// How many smoothing steps happened between two packets that arrived gapMs apart: the box makes one about every 73 ms (13.7 packets a second) and the
// link drops some, so a long gap holds several (measured: a gap of 200 ms held 3 steps). Packets that arrive together, or a normal 100 ms apart, are
// one step apart. 0 = a pause of more than 600 ms: the colours were not following each other, do not extrapolate across it.
int boxStepsForGap(uint32_t gapMs);

// Finding out the box's Speed of Diffusion from its packets alone (no knowledge of the picture). With the setting s the box moves every colour channel a fraction
// s of the way to the new picture with each packet, so after a sudden change the second step is (1 - s) times the first (40 %: 0.6 times). Whenever channels that
// were still start to move together (a scene cut, a flash), the least squares slope of the second step on the first over all of them (at least kSpeedMinChannels)
// estimates q = 1 - s. Real video keeps moving during the second step, which pushes such an estimate anywhere, while the clean changes all agree: so the answer
// is a vote, not a median. The latest kSpeedRing estimates vote for their bin of 0.05 (the box's speeds are multiples of 5 %); the winner is the answer once
// kSpeedMinEvents estimates exist, and is only called sure when it has at least kSpeedMinPeak votes, a quarter of all, and twice the runner-up's. (Measured on a real
// box at 75 % with normal video: 27 % voted for 75, 12 % for the runner-up; a median with a spread limit was wrong in 10 of 82 windows.) Packets are only used when no
// packet was lost between the four of them (boxStepsForGap == 1 for each) and values near black are ignored (the box's own black cut-off distorts them). This is
// advice only: the relay does not change its behaviour from it. Independent version: tools/reference/speed.py.
constexpr int kSpeedRing = 24, kSpeedMinEvents = 10, kSpeedMinChannels = 6, kSpeedMinPeak = 5;
// What the page shows is held steady: an answer is shown once the vote has been sure of it kSpeedShowRun estimates in a row, and replaced by a different one only after
// kSpeedChangeRun in a row (on a live picture the vote flickers between sure, unsure and a neighbouring value; the true speed rarely changes).
constexpr int kSpeedShowRun = 3, kSpeedChangeRun = 5;
struct SpeedDetect {
  uint8_t f[4][kZones][3] = {};     // the last four packets, the newest last
  uint8_t steps[4] = {};            // for each: boxStepsForGap since the packet before it (clamped to 255)
  int have = 0;                     // how many of f hold a packet (up to 4)
  float q[kSpeedRing] = {};         // the latest estimates of q = 1 - s
  int nq = 0, head = 0;             // how many are valid, and where the next one goes
  uint32_t events = 0;              // estimates made since the start
  int shown = -1;                   // the held answer (percent), -1 = none yet
  int cand = -1, run = 0;           // the answer the vote is sure of now, and for how many estimates in a row
};
struct SpeedResult {
  int estimates = 0;                // how many estimates the answer rests on (0..kSpeedRing)
  int percent = -1;                 // the box's Speed of Diffusion the vote chose, in 5 % steps (10..100); -1 = fewer than kSpeedMinEvents estimates yet
  bool sure = false;                // the winner clearly wins the vote
  int peak = 0, second = 0;         // votes of the winner and of the runner-up
};
void speedReset(SpeedDetect& d);
void speedPush(SpeedDetect& d, const uint8_t zones[kZones][3], int steps);   // steps = boxStepsForGap since the previous packet
SpeedResult speedResult(const SpeedDetect& d);

// "Box levels": the Sync Box broadcasts every value lowered and clipped, out = max(0, code - offset), offset 26 at Speed of Diffusion 100 % and 28 at 40 % (measured with
// tools/sync_probe; in between interpolated), and does not expand limited-range video. mode 0 leaves the zones as sent; 1 gives every lit value its offset back (the exact
// inverse wherever the box did not clip; 0 stays 0, so the first lit level is offset + 1); 2 does that and then stretches limited-range video (16-235) to the full range.
// Applied to the box's values (after Reaction boost, before adjustZones). Independent version: tools/reference/levels.py.
float boxLevelOffset(int boxSpeedPercent);
void boxLevels(float zones[kZones][3], int mode, int boxSpeedPercent);

// Colour temperature (-100 warm .. +50 cool, 0 neutral): the multipliers for a white point of 6500 K * 2^(temp / 100), from Tanner Helland's fit of the blackbody colours,
// relative to 6500 K and divided by the largest (no channel is raised, nothing clips). Vibrance (-1 .. 1): each zone moves away from (or toward) the middle of its brightest
// and darkest channel by 1 + v * (1 - saturation), so dull colours change most and max + min (the brightness) stays put. toneZones does vibrance, then the white point,
// clamped to 0..255. Independent version: tools/reference/tone.py.
void colourTempMultipliers(int temp, float out[3]);
void toneZones(float zones[kZones][3], const float white[3], float vibrance);

// The shared look applied to the box's 24 zone colours (0..255) once per Sync Box frame: saturation (around the luma), gamma, then brightness. out may equal raw.
void adjustZones(float out[kZones][3], const float raw[kZones][3], float brightness, float gamma, float saturation);
// One easing step of a target's shown colours (n LEDs, 3 floats each) towards the wanted ones times `trim`: cur += (tgt * trim - cur) * (1 - decay).
// Returns the largest distance still left after the step (0.5 or less = nothing visible left to ease).
float easeColours(float* cur, const float* tgt, int n, float trim, float decay);
// cur = tgt * trim (no easing: the first frame, or the picture is already slid in time by Motion smoothing).
void scaleColours(float* cur, const float* tgt, int n, float trim);
// Rounds n LEDs of whole-number-ish colours to bytes (clamped 0..255) into out: RGB, or (whiteMin) RGBW with the common part of the three taken out into W. Returns the bytes written.
size_t packColours(const float* cur, int n, bool whiteMin, uint8_t* out);

// The finishing stage of the output: what is done to one target's LEDs after every temporal stage (motion smoothing or easing) and just before the colours are rounded
// to bytes. It comes after the temporal stages on purpose: Reaction boost works earlier, on the Sync Box's own frames, so nothing here can fight it. All three parts are off
// by default (then the colours pass through untouched).
//  * black cut-off: an LED whose brightest channel is below blackCut (levels, 0 = off) goes fully dark, so dark noise stays black instead of shimmering. One level of hysteresis:
//    once dark, it needs blackCut + 1 to light again, so an LED sitting right at the edge does not flicker either.
//  * deadband (levels, 0 = off): a channel keeps the value it showed until the colour has moved more than this far from it (the anti-flicker hold). Channels under one level
//    are never held, so a fade to black reaches black. The price is up to `deadband` levels of standing error; 1 to 3 is plenty.
//  * dither: while the colours are moving, the rounding error of each channel is carried to the next frame (error feedback), so a slow fade or a dark scene shows its steps
//    between whole levels by flickering between the two neighbours instead of sticking to one. When the colours are still the exact rounded value is shown.
// State per LED (held, resid: 3 floats; dark: 1 byte) belongs to the caller; fresh = the state is not valid (first frame, or the settings changed). out gets whole numbers
// 0..255 as floats. Independent version: tools/reference/finish.py.
struct FinishParams { float deadband = 0.f; int blackCut = 0; bool dither = false; };
inline bool finishActive(const FinishParams& p) { return p.deadband > 0.f || p.blackCut > 0 || p.dither; }
void finishColours(const float* cur, int n, float* held, float* resid, uint8_t* dark, const FinishParams& p, bool moving, bool fresh, float* out);

// ---- one target's colour work in an output tick --------------------------------
// Everything the relay does to one target's LEDs between "the picture to show" (24 zones, already adjusted, boosted or slid in time) and the bytes that go to the
// network: mixing the LEDs from the zones (applyTable), the target's own saturation, blur and dark-outside, the temporal stage (easing toward the wanted colours, or
// none when Motion smoothing already slid the picture), the finishing stage and packing. It lives here, not in the relay, so the whole chain is tested on a PC.
// The state belongs to the caller (one per target); the caller allocates the buffers (n LEDs: tgt and cur n * 3 floats; the finishing stage's held, resid and fin
// n * 3 floats and dark n bytes, only needed while that stage is on).
struct TargetOutState {
  float* tgt = nullptr;                  // the wanted colours (the zones mixed onto the LEDs, before easing)
  float* cur = nullptr;                  // the colours shown (eased toward tgt * trim)
  float* held = nullptr;                 // the finishing stage's state and output (see finishColours)
  float* resid = nullptr;
  float* fin = nullptr;
  uint8_t* dark = nullptr;
  float lastZones[kZones][3] = {};       // the zones tgt was computed from: a tick with the same picture, settings and table reuses tgt
  bool tgtValid = false;
  int tgtN = 0;
  uint32_t tgtGen = 0xFFFFFFFF;
  bool curValid = false;                 // false: the next tick shows the wanted colours at once (no easing from stale colours)
  bool converged = false;                // after the tick: nothing visible is left to ease or slide (the caller may stop ticking)
  uint32_t finGen = 0xFFFFFFFF;          // the settings generation the finishing state belongs to
};
struct TargetOutParams {
  const Entry* table = nullptr;          // n entries
  int n = 0;
  int single = -1;                       // >= 0: a single-colour light (SingleMode): every LED shows singleColour(zones, singleMask, single) instead of the table
  uint32_t singleMask = 0;
  const float (*zones)[3] = nullptr;     // the picture to show: kZones colours
  uint32_t gen = 0;                      // the settings generation: when it changes, nothing is reused
  SmoothInfo smooth = {0, -1, 0, 0, 0u, 0u};
  bool vivid = false;
  float sat = 1.f;                       // the target's own saturation (1 = untouched)
  float white[3] = {1.f, 1.f, 1.f};      // the target's own white balance: a gain per channel (1 = untouched)
  bool linearLight = false;              // mix (and blur) the LEDs in linear light (gamma 2.2), then encode back before saturation (experimental; ignored with vivid blending)
  int blur = 0;                          // blur along the picture part, in LEDs (0 = off)
  float* blurScratch = nullptr;          // blurScratchFloats(n, spanFirst, spanLast) floats; no blur when null
  bool darkOut = false;
  int spanFirst = -1, spanLast = -1;     // the TV part of the strip (-1 = none)
  float trim = 1.f;                      // the target's brightness
  bool testing = false;                  // the zones are a test pattern: the wanted colours are not kept for reuse
  bool interp = false;                   // the zones were slid in time by Motion smoothing: no easing on top
  bool motionSettled = true;             // ... and Motion smoothing has reached the newest picture
  float smoothing = 0.f, dtMs = 0.f, refMs = 1000.f / 30.f;   // Smoothing over time and the time since the previous tick (see smoothDecay)
  FinishParams finish;
  bool finishBuffers = false;            // the state's finishing buffers are allocated for n LEDs (the stage runs only then)
  bool whiteMin = false;                 // RGBW output
};
// Linear light (gamma 2.2) for "Blend in linear light": decoding through a 256-entry table (interpolated), encoding through a 256-entry table indexed by the square root of
// the linear value (fine near black, where the curve is steepest). Within about half a level of the exact powers (tools/reference/linear.py).
float linearDecode(float v);
float linearEncode(float v);
// Runs the chain and writes the bytes (n * 3, or n * 4 for RGBW) to out; returns how many. reused (may be null): the wanted colours were kept from the previous tick.
size_t targetOutTick(const TargetOutParams& p, TargetOutState& s, uint8_t* out, bool* reused = nullptr);
// The scratch blurColours needs for the picture part first..last of n LEDs (first < 0 = the whole strip), in floats.
int blurScratchFloats(int n, int first, int last);

// Vivid blending between two zone colours. Mixing two colours in RGB (red and green half and half is a dull dark yellow) turns unlike hues into
// grey or brown in between. This blends along the colour wheel instead: the hue takes the shorter way round from one colour to the other (red -> orange ->
// yellow -> green), saturation and brightness blend straight. A grey or black end has no hue of its own and takes the other end's. w = 0 gives a, 1 gives b.
void vividBlend(const float a[3], const float b[3], float w, float out[3]);
// Switches off every LED (n colours, 3 floats each) outside the TV part first..last (the strip's own numbers within the run). Nothing happens when
// no TV part is set (first < 0), so a strip without one never goes dark.
void darkOutside(float* rgb, int n, int first, int last);

// How soft the colour changes where one zone ends and the next begins. Each LED blends two zones (colour = zone[a] * (1 - f/255) + zone[b] * (f/255), f
// running from 0 at the first zone's centre to 255 at the next one's, the line between them at 127.5). percent steepens that around the line: 0 leaves
// it as it is (smooth), 100 snaps every LED to the zone it sits in (hard edges, like the Sync Box's own strip), in between the change is squeezed into a
// narrower band. Entries that use one zone (the stretch beyond the TV) are left alone. Not for phone-calibrated tables.
void sharpenTable(Entry* table, int count, int percent);

// Saturation of finished LED colours (r, g, b as 0..255 floats, 3 per LED): 1 leaves them, 0 makes them grey, above 1 pushes each away from the grey of
// the same brightness. Results are clamped to 0..255.
void saturateColours(float* rgb, int n, float sat);

// The runs of consecutive LEDs that follow `zone` more than any other zone (each LED's table entry blends zone a and zone b; it belongs to a when f < 128, else to b).
// out[k] = {first LED, number of LEDs}; returns the number of runs (at most maxRuns). The setup page lights these when a zone is clicked on the picture map.
int zoneRuns(const Entry* table, int count, int zone, int out[][2], int maxRuns);

// How many LEDs follow each picture zone: an LED adds (1 - f/255) to zone a and f/255 to zone b of its table entry, so the 24 numbers add
// up to `count`. The setup page draws this as the "picture map" (which part of the screen each target pulls from). LEDs past the ends of the
// TV hold the corner zone, so the corners usually come out highest.
void zoneUsage(const Entry* table, int count, float out[kZones]);

// out[i*3 + c] = colour of LED i.
void applyTable(const Entry* table, int count, const float zones[kZones][3], float* out, const SmoothInfo& smooth, bool vivid = false);   // vivid: blend zones with vividBlend()

// ---- spatial smoothing: blur along a strip ---------------------------------
// The "Blur (LEDs)" setting (0 = off) as the half width of each of three box averages run one after the other; together they come close to a Gaussian with
// sigma = blurLeds / 2 LEDs (blur 5: three averages 5 LEDs wide, sigma about 2.5). At least 1 when blurLeds > 0.
int blurHalfWidth(int blurLeds);
// Blurs LEDs first..last (the picture part of a strip; first < 0 = the whole strip) of n colours (3 floats each) in place. The two ends of that part are
// held (the first and last LED are repeated beyond it), so the LEDs outside the part are not touched and nothing leaks in from them.
// scratch: room for 2 * (last - first + 1) * 3 floats.
void blurColours(float* rgb, int n, int first, int last, int blurLeds, float* scratch);

// ---- motion smoothing: time interpolation between Sync Box pictures ----------
// The box sends about 14 frames a second but a new picture only about every 100 ms, and they reach the board unevenly (bursts, gaps). Instead of jumping to
// each picture, the output slides from one to the next, shown about one picture interval late. Pictures are the 24 zones (already adjusted for
// brightness / gamma / saturation). Each picture is placed on a slowly adjusting clock (so bursts and gaps do not make the motion lurch); pictures that
// arrive within 25 ms of the previous one replace it (a burst is one picture). Independent implementation: tools/reference/motion.py.
constexpr int kMotionKnots = 4;
struct MotionKnot { uint32_t ms = 0; float z[kZones][3] = {}; };
struct Motion {
  MotionKnot k[kMotionKnots];       // the latest pictures, the newest last
  int n = 0;                        // how many are in use
  uint32_t lastRawMs = 0;           // when the newest picture really arrived
  float periodMs = 100.f;           // the clock's estimate of the time between pictures
};
void motionReset(Motion& m);
void motionPush(Motion& m, uint32_t nowMs, const float zones[kZones][3]);
// The picture to show at time timeMs (holds the oldest before the first knot and the newest after the last one). True when the newest picture has been
// reached, or when the pictures still to be slid through are all identical (a still picture): nothing changes until a different one arrives, so the caller
// can stop producing output. No picture yet: all zones 0 and true.
bool motionAt(const Motion& m, uint32_t timeMs, float out[kZones][3]);
// How far behind the newest picture to show: percent (0..100) of one picture interval.
float motionDelayMs(const Motion& m, int percent);

// ---- Predict between packets (setting look.predict): no added delay ----------
// A newer box sends a frame about every 38 ms, but Wi-Fi hands them to the relay in batches about every 100 ms, and the relay held the newest packet in between.
// This keeps the lights moving instead, by predicting what the box sends next. The box smooths: every frame moves the fraction s (Speed of Diffusion) of the way
// to the picture, so from two packets the picture it is heading for is T = y + K (y - previous y) (K = leadFactor at full boost, the change taken through the
// quiet rule above), and after j frame intervals it is at P(j) = T + (y - T) q^j, q = 1 - s. Reaction boost is applied to that (P + b (T - P); at j = 0 this is
// exactly the plain Reaction boost), and a picture that keeps moving the same way is carried on, damped: half of the target's change per frame, only while its
// last two changes agree in direction, each at least kPredictTrendDead levels and at most kPredictTrendJump (bigger is a cut or a flash). It stops after
// kPredictMaxSteps frame intervals and waits for the next packet, which replaces the prediction. The box's frame interval is measured from the packets
// (count per second, so batching does not matter). Simulated with a newer box's timing: slow pans 2.2 times smoother and 36 % closer to the picture than holding,
// no overshoot on cuts; on real video recordings 6-9 % more frame-to-frame change (more motion, or more noise: judge it on the lights). Independent
// implementation: tools/reference/predict.py.
constexpr float kPredictMaxSteps = 4.f, kPredictTrendDamp = 0.5f, kPredictTrendDead = 2.f, kPredictTrendJump = 24.f;
constexpr float kPredictDefaultFrameMs = 73.f, kPredictFrameMinMs = 15.f, kPredictFrameMaxMs = 150.f;
constexpr uint32_t kPredictWindowMs = 1000;
constexpr int kPredictWindowMin = 6;
struct Predict {
  bool valid = false;
  float y[kZones][3] = {};          // the newest packet
  float hist[3][kZones][3] = {};    // the latest targets, the newest last, each one frame after the one before
  int nHist = 0;
  uint32_t lastMs = 0;              // when the newest packet arrived
  float q = 0.f;                    // what is left of a change after one frame of the box's smoothing (1 - s; 0 at 100 %)
  float frameMs = kPredictDefaultFrameMs;   // the box's frame interval as measured
  bool frameKnown = false;
  uint32_t winStartMs = 0;          // the measuring window: when it started and how many packets it holds
  int winN = 0;
};
void predictReset(Predict& p);
// steps = boxStepsForGap since the packet before (0 = the first packet, or after a pause: start over); speedPercent = the Box speed setting
void predictPush(Predict& p, uint32_t nowMs, const uint8_t zones[kZones][3], int speedPercent, int steps);
// The picture to show at nowMs with Reaction boost `boost` (0..1). True when it no longer changes until the next packet. No packet yet: zeros and true.
bool predictAt(const Predict& p, uint32_t nowMs, float boost, float out[kZones][3]);

// ---- one colour for a whole light (a lamp or bulb: the "single colour" layout) ----
// The zones are not equally big (each is the average over a window of the picture, docs/PROTOCOL.md): an average over the picture weighs each by its window's area,
// relative to the 60 x 240 px side strips of the middle rows: 1.25 for the 300 x 60 bands of the top and bottom rows, 5 for the 300 x 240 windows inside the middle rows.
// Modes: average (by area), dominant (by area times saturation squared: the strongest colour wins over a grey background), ambient (by area times darkness squared: the
// overall tone counts more than a few bright highlights), lightest (the zone with the highest luma). Zone sets: all, the top row, the right column, the bottom row, the
// left column. Independent version: tools/reference/single.py.
enum SingleMode { kSingleAverage = 0, kSingleDominant = 1, kSingleAmbient = 2, kSingleLightest = 3 };
uint32_t singleMask(int zoneSet);                 // 0 all, 1 top, 2 right, 3 bottom, 4 left: bit z = zone z
float singleWeight(int zone);
void singleColour(const float zones[kZones][3], uint32_t mask, int mode, float out[3]);
// The picture map of such a light: its n LEDs shared among the zones of the mask by area (they all follow the same colour).
void singleUsage(uint32_t mask, int n, float out[kZones]);

// ---- fading in and out when the stream starts and stops (Look > Fade in / out) ----
// The brightness factor (0..1) of a fade: dir +1 fades in from `from` to 1, dir -1 fades out from `from` to 0, over fadeMs along a smoothstep (no sudden start or end);
// dir 0 = no fade (1). A fade that reverses half way passes the factor it had reached as `from`, so the light never jumps.
float fadeGain(int dir, uint32_t elapsedMs, int fadeMs, float from);

// ---- Limit flashes (comfort, photosensitivity) ----------------------------------
// Once per output tick each zone's brightness (its brightest channel) may change by at most maxPerSecond * dt (dt counted as at most 100 ms). A zone that would change
// more is shown at the limited brightness: the new colour scaled down, or (when the new picture is black there) the previous colour dimmed. The setting 1..100 is the
// time a change from black to full white may take, in tens of ms: flashLimitRate(setting) = 25500 / setting levels a second. Independent version: tools/reference/flash.py.
struct FlashLimit { bool valid = false; float z[kZones][3] = {}; };
inline float flashLimitRate(int setting) { return 25500.f / (float)(setting < 1 ? 1 : (setting > 100 ? 100 : setting)); }
// out = what to show; true when every zone shows its input (nothing left to catch up: the caller may stop ticking).
bool flashLimitStep(FlashLimit& f, const float in[kZones][3], float dtMs, float maxPerSecond, float out[kZones][3]);

// ---- scene cuts ----------------------------------------------------------------
// "Snap on scene cuts": a packet in which at least kCutZones of the 24 zones changed by more than kCutLevels (the largest of the three channels) since the previous
// packet is a cut (half the picture jumping at once), and the relay then shows it at once instead of smoothing into it. On the recordings in tools/reference/data it
// finds the test patterns' changes (16-17 in about 40 s) and 9 in 28 s of a TV programme. Independent version: tools/reference/cuts.py.
constexpr int kCutZones = 12, kCutLevels = 60;
bool isSceneCut(const uint8_t prev[kZones][3], const uint8_t now[kZones][3]);

// ---- adaptive smoothing: the One Euro filter (Casiez, Roussel and Vogel, CHI 2012) -------------------------------------------------------------
// A low-pass filter on the 24 zone colours whose cutoff rises with the speed of the change: a still or slowly drifting picture is smoothed hard (no shimmer), a fast
// change passes almost at once (no lag). Run once per output tick with the time since the previous one. The speed is estimated per zone (the fastest of its three
// channels, low-passed at kEuroDCutoff Hz), so the channels of a zone share one cutoff and its hue does not shift while it changes. A gap longer than kEuroMaxDtMs
// counts as kEuroMaxDtMs (the relay stops ticking while the picture is still; the new picture only just arrived). Measured with tools/smoothness.py: at calm 50 it is
// smoother than Smoothing over time 0.5 on video and on a slow pan, with no extra delay on a big change; small changes are slowed (half way after about 120 ms for a
// change of 20 levels). Independent version: tools/reference/adaptive.py.
constexpr float kEuroDCutoff = 1.f;
constexpr float kEuroMaxDtMs = 100.f;
struct OneEuro {
  bool valid = false;
  float x[kZones][3] = {};               // the filtered colours
  float prev[kZones][3] = {};            // the previous input
  float speed[kZones] = {};              // the low-passed speed of each zone, levels per second
};
// calm 1..100 (0 = off, not passed here): the cutoff at rest (3.8 Hz at 1 .. 0.04 Hz at 100) and how strongly the speed raises it (0.02 .. 0.002 Hz per level/s).
void oneEuroParams(int calm, float* minCutoff, float* beta);
void oneEuroReset(OneEuro& f, const float zones[kZones][3]);   // start at this picture (also what the first step does)
// One tick: out = the filtered picture. True when it is within half a level of the input everywhere (nothing visible left to move: the caller may stop ticking).
bool oneEuroStep(OneEuro& f, const float zones[kZones][3], float dtMs, int calm, float out[kZones][3]);

// ---- delay tracking --------------------------------------------------------
// The last kRttSamples round trips to one target (a probe packet there and back, in milliseconds; a probe that got no answer counts as lost).
// The one-way network delay is taken as half of it. Plain arrays, no allocation.
constexpr int kRttSamples = 20;
struct RttRing {
  float ms[kRttSamples] = {};       // < 0 = lost
  int head = 0, count = 0;          // next slot to write; how many slots hold a probe (up to kRttSamples)
};
struct RttSummary {
  int samples = 0, lost = 0;        // probes in the ring; how many of them got no answer
  float avgMs = -1, minMs = -1, maxMs = -1;   // over the answered ones (-1 = none answered yet)
};
void rttAdd(RttRing& r, float ms);
RttSummary rttSummary(const RttRing& r);
// An estimate of how long a WLED needs to show a frame it has received: it clocks the LEDs out one after the other (about 30 microseconds each for
// WS281x strips, over the strip's whole configured length) and a received frame waits on average half a refresh for the next one. fps = the refresh rate
// WLED reports (0 = unknown: only the clocking-out time is counted). It is a model, not a measurement.
float wledShowMs(int totalLeds, float fps);

// ---- DDP (UDP 4048) ---------------------------------------------------------
constexpr size_t kDdpHeader = 10;
constexpr size_t kDdpMaxData = 1440;
// Writes the 10-byte header. dataType: 0x0B = RGB 8-bit, 0x1B = RGBW 8-bit. byteOffset = LED index * bytes per LED.
void ddpHeader(uint8_t* out, uint8_t seq, uint8_t dataType, uint32_t byteOffset, uint16_t length, bool push);

}  // namespace fwb
