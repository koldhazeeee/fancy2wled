// Which zones each LED of a layout follows, for test/mock_device.js: the picture map of the fake relay is worked out as
// the board works it out (crates/fwb-core/src/layout.rs, which has the tests).
'use strict';

const OUT_MAX = 2.0, DEAD = 0.02, DEFAULT_ASPECT = 9 / 16;

/* ------------------------------------------------------- uv -> table rule */
var EDGE = { top: [0, 1, 2, 3, 4, 5], right: [5, 11, 17, 23], bottom: [18, 19, 20, 21, 22, 23], left: [0, 6, 12, 18] };
function clamp01(x) { return x < 0 ? 0 : (x > 1 ? 1 : x); }
// Where along its edge each zone looks (fraction of the picture width for top / bottom, height for left / right): the middle of the window the box
// averages for that zone. Not an even grid: measured with tools/sync_probe, see docs/PROTOCOL.md. Same numbers as crates/fwb-core/src/layout.rs. Index 0: the first box (six
// windows across); 1: the newer box (four per edge, its corner zones on the sides), chosen with setBoxGeometry (the board's box.layout).
var POS_ACROSS = [[0.0797, 0.2359, 0.3922, 0.5797, 0.7359, 0.8922], [0.0083, 0.2346, 0.4065, 0.5938, 0.7664, 0.9917]];
var POS_DOWN = [[0.0287, 0.3356, 0.6134, 0.9736], [0.1111, 0.3574, 0.6352, 0.8889]];
var EDGE_POS = null;
function setBoxGeometry(g) {
  var k = (g === 1 || g === 'newer') ? 1 : 0;
  EDGE_POS = { top: POS_ACROSS[k], bottom: POS_ACROSS[k], left: POS_DOWN[k], right: POS_DOWN[k] };
  return k;
}
setBoxGeometry(0);
function interp(edge, t) {
  var z = EDGE[edge], p = EDGE_POS[edge], k = z.length, j0 = 0;
  if (t <= p[0]) return [z[0], z[1], 0];
  if (t >= p[k - 1]) return [z[k - 1], z[k - 1], 0];
  while (j0 + 2 < k && t >= p[j0 + 1]) j0++;
  return [z[j0], z[j0 + 1], Math.min(255, Math.max(0, Math.floor((t - p[j0]) / (p[j0 + 1] - p[j0]) * 255 + 0.5)))];
}
function edgeOf(u, v) {
  var cu = clamp01(u), cv = clamp01(v);
  if (u > 0 && u < 1 && v > 0 && v < 1) {
    var d = [['top', v], ['bottom', 1 - v], ['left', u], ['right', 1 - u]], best = d[0];
    for (var i = 0; i < d.length; i++) if (d[i][1] < best[1]) best = d[i];
    return best[0];
  }
  if (cv <= 0) return 'top';
  if (cv >= 1) return 'bottom';
  if (cu <= 0) return 'left';
  return 'right';
}
var EDGE_NAMES = ['top', 'right', 'bottom', 'left'];
// edge (optional): force the border to take the colour from, as a name or 0 top / 1 right / 2 bottom / 3 left
function uvToEntry(u, v, aspect, edge) {
  aspect = aspect || DEFAULT_ASPECT;
  var e = (typeof edge === 'number') ? EDGE_NAMES[edge] : (edge || edgeOf(u, v)), horiz = (e === 'top' || e === 'bottom');
  var ent = interp(e, horiz ? clamp01(u) : clamp01(v));
  var over = horiz ? Math.max(0, -u, u - 1) : Math.max(0, -v, v - 1) * aspect;          // overshoot along the edge, in picture widths
  over = Math.max(0, over - DEAD);                                                       // small overshoot at a corner does not count
  ent.push(Math.min(255, Math.max(0, Math.floor(Math.min(over, OUT_MAX) / OUT_MAX * 255 + 0.5))));
  return ent;
}

/* --------------------------------------------------------- manual layouts */
// One straight run along one side of the picture. edge: 'top' (ceiling: top row of the colour map), 'bottom', 'left',
// 'right' (or 0..3). led0Right: LED 0 at the right end of a top/bottom run, or at the bottom end of a left/right run.
function tableLinear(count, led0Right, spanFirst, spanLast, edge) {
  var first = 0, last = count - 1;
  if (spanFirst != null && spanFirst >= 0) { first = spanFirst; last = spanLast; }
  var name = (typeof edge === 'number') ? EDGE_NAMES[edge] : (edge || 'top');
  var width = Math.max(1, last - first + 1), out = [];
  for (var i = 0; i < count; i++) {
    var t = (i - first + 0.5) / width;
    if (led0Right) t = 1 - t;
    var uv = name === 'bottom' ? [t, 1] : (name === 'left' ? [0, t] : (name === 'right' ? [1, t] : [t, 0]));
    out.push(uvToEntry(uv[0], uv[1], DEFAULT_ASPECT, name));
  }
  return out;
}
function autoSides(count, aw, ah) {
  var tot = 2 * (aw + ah), top = Math.floor(count * aw / tot + 0.5), right = Math.floor(count * ah / tot + 0.5);
  return [top, right, top, count - 2 * top - right];
}
function tableLoop(count, startCorner, ccw, sides, shift, aw, ah) {
  var s = sides ? sides.slice() : autoSides(count, aw || 16, ah || 9);
  if (s[0] + s[1] + s[2] + s[3] !== count || s.some(function (x) { return x <= 0; })) return null;
  var offs = [0, s[0], s[0] + s[1], s[0] + s[1] + s[2]], off = offs[startCorner] + (shift || 0), names = ['top', 'right', 'bottom', 'left'], out = [];
  for (var i = 0; i < count; i++) {
    var idx = (ccw ? off - 1 - i : off + i) % count;
    if (idx < 0) idx += count;
    var e = 0;
    while (e < 3 && idx >= s[e]) { idx -= s[e]; e++; }
    var t = (idx + 0.5) / s[e];
    if (e === 2 || e === 3) t = 1 - t;
    var ent = interp(names[e], t);
    ent.push(0);
    out.push(ent);
  }
  return out;
}

module.exports = { tableLinear, tableLoop };
