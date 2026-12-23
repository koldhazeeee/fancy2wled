"""Reference implementation (independent of the C++) of "Predict between packets" and the quiet Reaction boost, for the golden vectors in test/golden.txt.

Mirrors leadApplyQuiet / predictPush / predictAt in crates/fwb-core + crates/fwb-core: see there for the reasoning. In short:

* The box smooths its own output: every frame moves the fraction s (its Speed of Diffusion) of the way to the picture. From two packets in a row the picture it is
  heading for (the target) is T = y + K (y - previous y), K = q^m / (1 - q^m), q = 1 - s, m = frames between them (Reaction boost uses a share of K).
* A newer box sends a frame about every 38 ms but Wi-Fi hands them to the relay in batches about every 100 ms. Between batches the relay holds the last
  packet. Predicting instead: after j frame intervals the box is at P(j) = T + (y - T) q^j; Reaction boost is applied on top (P + b (T - P)), and a picture
  that keeps moving the same way (a pan, a fade) is carried on, damped. Nothing is shown late: at the next batch the prediction is replaced by what came.
* Quiet: the box rounds to whole levels, so a change of one level between two packets is mostly rounding. Reaction boost (and the target) ignore it, so near
  black it does not magnify the rounding into shimmer.
"""

ZONES = 24
QUIET = 1.0          # a change of at most this many levels between two packets is rounding: not boosted
MAX_STEPS = 4.0      # predict at most this many frame intervals past the newest packet, then hold
TREND_DAMP = 0.5     # share of the picture's own movement (per frame) that is carried on
TREND_DEAD = 2.0     # both of the last two target changes must be at least this big ...
TREND_JUMP = 24.0    # ... and at most this big (a bigger one is a cut or a flash, not a movement)
DEFAULT_FRAME_MS = 73.0   # the box's frame interval until it is measured (the first box's)
WINDOW_MS = 1000     # the frame interval is measured over windows of at least this long ...
WINDOW_MIN = 6       # ... holding at least this many packets
FRAME_MIN_MS, FRAME_MAX_MS = 15.0, 150.0


def lead_factor(boost, speed_percent, steps):
    """Same as leadFactor() in crates/fwb-core."""
    b = min(1.0, max(0.0, boost))
    k = 0.0
    if speed_percent < 100 and steps > 0:
        q = 1.0 - max(10, speed_percent) / 100.0
        qm = q ** min(8, steps)
        k = qm / (1.0 - qm)
    return b * k


def quiet(y, y_prev):
    """The change between two packets with rounding (at most QUIET levels) taken as no change."""
    d = y - y_prev
    return 0.0 if abs(d) <= QUIET else d


def lead_apply_quiet(y, y_prev, factor):
    """Same as leadApplyQuiet() in crates/fwb-core: Reaction boost of one channel, ignoring a change of one level."""
    return min(255.0, max(0.0, y + factor * quiet(y, y_prev)))


def _clamp(v):
    return min(255.0, max(0.0, v))


class Predict:
    def __init__(self):
        self.valid = False
        self.y = [0.0] * (ZONES * 3)
        self.hist = []                  # the latest targets (up to 3), the newest last, all one frame apart
        self.last = 0
        self.q = 0.0
        self.frame_ms = DEFAULT_FRAME_MS
        self.known = False
        self.win_start = 0
        self.win_n = 0

    def push(self, now, zones, speed_percent, steps):
        """zones: 72 whole levels; steps: boxStepsForGap since the packet before (0 = the first, or after a pause)."""
        z = [float(v) for v in zones]
        self.q = 0.0 if speed_percent >= 100 else 1.0 - max(10, speed_percent) / 100.0
        if not self.valid or steps <= 0:
            self.valid = True
            self.y = z
            self.hist = [list(z)]
            self.last = now
            self.win_start, self.win_n = now, 1
            return
        self.win_n += 1
        if now - self.win_start >= WINDOW_MS and self.win_n >= WINDOW_MIN:
            iv = min(FRAME_MAX_MS, max(FRAME_MIN_MS, float(now - self.win_start) / (self.win_n - 1)))
            self.frame_ms = 0.7 * self.frame_ms + 0.3 * iv if self.known else iv
            self.known = True
            self.win_start, self.win_n = now, 1
        k = lead_factor(1.0, speed_percent, steps)
        t = [_clamp(v + k * quiet(v, p)) for v, p in zip(z, self.y)]
        if steps != 1:                  # frames were lost in between: the target changes are not one frame apart
            self.hist = []
        self.hist = (self.hist + [t])[-3:]
        self.y = z
        self.last = now

    def at(self, now, boost):
        """(72 values to show at time now, settled): settled = the prediction no longer changes (until the next packet)."""
        if not self.valid:
            return [0.0] * (ZONES * 3), True
        b = min(1.0, max(0.0, boost))
        j = min(MAX_STEPS, max(0.0, (now - self.last) / self.frame_ms))
        qj = self.q ** j
        t = self.hist[-1]
        trend = len(self.hist) == 3
        out, moving = [], False
        for i in range(ZONES * 3):
            y, ti = self.y[i], t[i]
            base = ti + (y - ti) * qj * (1.0 - b)
            tr = 0.0
            if trend:
                d1 = self.hist[1][i] - self.hist[0][i]
                d2 = self.hist[2][i] - self.hist[1][i]
                if abs(d1) >= TREND_DEAD and abs(d2) >= TREND_DEAD and (d1 > 0) == (d2 > 0) and abs(d1) <= TREND_JUMP and abs(d2) <= TREND_JUMP:
                    tr = 0.5 * (d1 + d2)
            if tr != 0.0 or (0.0 < self.q and b < 1.0 and abs(y - ti) > 0.0):
                moving = True
            out.append(_clamp(base + TREND_DAMP * tr * j))
        return out, (j >= MAX_STEPS or not moving)
