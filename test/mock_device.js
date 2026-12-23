// A fake relay for developing and testing the web UI without hardware.
//   node test/mock_device.js [port]      then open http://localhost:8099/
'use strict';
const http = require('http');
const fs = require('fs');
const path = require('path');

const WEB = path.join(__dirname, '..', 'web');
const TYPES = { '.html': 'text/html; charset=utf-8', '.js': 'application/javascript', '.css': 'text/css' };
const ROUTES = { '/': 'index.html', '/style.css': 'style.css' };

const A = require('./mock_layout.js');

// How many of a target's LEDs follow each of the 24 zones (what the firmware's zoneUsage() reports).
// The firmware's sharpenTable(): 0 = smooth, 100 = every LED takes the zone it sits in, in between the change is squeezed into a narrower band.
function sharpen(tbl, pct) {
  if (!(pct > 0)) return tbl;
  return tbl.map(e => {
    if (e[0] === e[1]) return e;
    const f = pct >= 100 ? (e[2] < 127.5 ? 0 : 255) : Math.min(255, Math.max(0, (e[2] - 127.5) / (1 - pct / 100) + 127.5));
    return [e[0], e[1], Math.floor(f + 0.5), e[3]];
  });
}

function usageOf(wled, layout, sharp) {
  const n = wled.count | 0, out = new Array(24).fill(0);
  if (n <= 0 || n > 1000) return out;
  if (layout.type === 'single') {                // like the board: the LEDs shared among the chosen zones by the size of their windows
    const zs = { top: [0, 1, 2, 3, 4, 5], bottom: [18, 19, 20, 21, 22, 23], left: [0, 6, 12, 18], right: [5, 11, 17, 23] }[layout.zones] || Array.from({ length: 24 }, (_, z) => z);
    const w = z => (Math.floor(z / 6) % 3 === 0 ? 1.25 : (z % 6 === 0 || z % 6 === 5 ? 1 : 5)), tot = zs.reduce((a, z) => a + w(z), 0);
    zs.forEach(z => { out[z] = n * w(z) / tot; });
    return out.map(v => Math.round(v * 10) / 10);
  }
  let tbl = null;
  if (layout.type === 'loop') tbl = A.tableLoop(n, layout.corner | 0, !!layout.ccw, (layout.sides && layout.sides[0] > 0) ? layout.sides : null, layout.shift | 0, 16, 9);
  if (!tbl) tbl = A.tableLinear(n, !!layout.led0Right, layout.spanFirst, layout.spanLast, layout.edge || 'top');
  tbl = sharpen(tbl, sharp | 0);
  tbl.forEach(e => { out[e[0]] += 1 - e[2] / 255; out[e[1]] += e[2] / 255; });
  return out.map(v => Math.round(v * 10) / 10);
}

function newTarget(i) {
  const t = { name: 'Target ' + (i + 1), kind: 'wled', enabled: true, trim: 1, sharp: 0, sat: 1, white: [1, 1, 1], linear: false, vivid: false, darkOutside: false, blur: 0,
    wled: { host: '', start: 0, count: 0, turnOn: true, restore: true, brightness: -1 },
    layout: { type: 'linear', edge: 'top', led0Right: false, spanFirst: -1, spanLast: -1, corner: 0, ccw: false, sides: [0, 0, 0, 0], shift: 0, hasTable: false } };
  Object.defineProperty(t, 'usage', { enumerable: true, get() { return usageOf(this.wled, this.layout, this.sharp); } });   // like the firmware, derived from the settings
  return t;
}

function createDevice(opts) {
  opts = opts || {};
  const calls = [];
  const state = {
    cfg: { targets: [newTarget(0)],
      look: { brightness: 1, gamma: 1, saturation: 1, smoothing: 0.5, boost: 0, boxSpeed: 40, motion: 0, adaptive: 0, snapCuts: false, fadeMs: 0, levels: 'sent', temperature: 0, vibrance: 0, flashLimit: 0, deadband: 0, blackCut: 0, dither: false, smoothOut: 100, fps: 30 }, box: { host: '' },
      ota: { enabled: false, passSet: false },
      relay: { enabled: true, tvOff: { mode: 'handback', seconds: 15 } }, security: { pagePass: false }, mqtt: { enabled: false, host: '', port: 1883, user: '', passSet: false, base: '', discovery: 'homeassistant', perf: false } },
    calActive: false, maps: {}, test: null, total: opts.total || 600
  };
  // like the firmware, the first target is also available under its old names (wled / layout)
  const alias = () => { state.cfg.wled = state.cfg.targets[0].wled; state.cfg.layout = state.cfg.targets[0].layout; };
  alias();
  const json = (res, code, obj) => { const s = JSON.stringify(obj); res.writeHead(code, { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(s) }); res.end(s); };
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://x');
    const p = url.pathname;
    if (req.method === 'GET' && ROUTES[p]) {
      const f = path.join(WEB, ROUTES[p]);
      res.writeHead(200, { 'Content-Type': TYPES[path.extname(f)] });
      return res.end(fs.readFileSync(f));
    }
    if (req.method === 'GET') {
      calls.push('GET ' + p);
      // as the board: the searches and the questions to devices are answered only to the page's own requests
      if (/^\/api\/(wifi\/scan|(wled|govee)\/(discover|info))$/.test(p) && !req.headers['x-fwb-page']) return json(res, 403, { error: 'Refused: this look-up is for the setup page.' });
      if (p === '/api/status') {
        if (state.refuse) return json(res, 403, { error: state.refuse });
        // a name points to some address (192.0.2.51) unless the test says it was not found yet; an IP address is its own address
        const addrOf = h => !h ? '' : (/^\d+\.\d+\.\d+\.\d+$/.test(h) ? h : (state.nameNotFound ? '' : '192.0.2.51'));
        const targets = state.cfg.targets.map(t => ({ name: t.name, kind: t.kind || 'wled', host: t.wled.host, ip: addrOf(t.wled.host), ipAge: addrOf(t.wled.host) ? 7 : -1, enabled: t.enabled, ok: !!t.wled.host, leds: t.kind === 'govee' ? t.wled.count : ((state.totals && state.totals[t.wled.host]) || state.total), wledName: 'WLED', lat: (state.lat && state.lat[t.name]) || {} }));   // delay tracking: state.lat[name] = the "lat" object the board reports
        return json(res, 200, { ver: state.version || 'mock', mode: state.apMode ? 'ap' : 'sta', ssid: 'TestNet', ip: '192.0.2.10', hostname: 'fancy2wled', rssi: -50, uptime: 5, state: state.relayState || 'waiting for the Sync Box', https: false, heap: 1e5, heapMin: 9e4, channel: 6,
          enabled: state.cfg.relay.enabled, mqtt: { enabled: state.cfg.mqtt.enabled, connected: state.cfg.mqtt.enabled && !!state.cfg.mqtt.host, error: '', base: 'fancy2wled/abcd' },
          features: { phoneCal: false }, reset: state.reset || { code: 1, reason: 'power on', unexpected: false },
          box: { fps: state.boxProblem ? 0 : 13.4, age: 50, sender: '192.0.2.20', host: state.cfg.box.host || '', ignored: state.ignored || { n: 0, ip: '', agoMs: -1 }, speed: state.speed || { pct: -1, n: 0, mixed: false, agree: 0, changes: 0, need: 10 }, problem: !!state.boxProblem, cuts: 3, net: state.net || { seconds: 60, packets: 820, bursts: 260, lost: 12, hist: [260, 4, 2, 10, 60, 300, 150, 20, 8, 4, 2] }, tvOff: !!state.tvOff, blackS: state.tvOff ? 31 : (state.blackS || 0), frames: { understood: 1200, newLayout: state.boxProblem ? 340 : 0, unreadable: 2 } }, targets, wled: { host: targets[0].host, ok: targets[0].ok, leds: state.total, name: 'WLED' } });
      }
      if (p === '/api/config') return json(res, 200, state.cfg);
      if (p === '/api/leds') return json(res, 200, { targets: state.cfg.targets.map((t, i) => (state.leds && state.leds[i]) || { leds: 0, rgb: '' }) });   // state.leds[i] = what target i shows
      if (p === '/api/diag') return json(res, 200, { format: 'fancy2wled-diagnostics', version: 1, firmware: 'mock', relay: { frames: { understood: 1200, newLayout: 340, unreadable: 2 }, samples: [{ ageMs: 100, class: 'sync box framing, payload not understood', len: 90, checksumOk: true, hex: '55aa5a55' }] } });
      if (p === '/api/zones') return json(res, 200, { age: state.zonesAge != null ? state.zonesAge : 40, zones: state.zones || Array.from({ length: 24 }, () => [0, 0, 0]) });
      if (p === '/api/wled/discover') return json(res, 200, { devices: [{ name: 'wled-test', ip: '192.0.2.50', host: 'wled-test.local' }] });
      if (p === '/api/wled/info') {
        const h = url.searchParams.get('host');
        // a device whose name and version carry markup (anything on the network can answer there), one whose state could not be read (no on / bri), one that is off
        if (h === 'wled-markup.local') return json(res, 200, { name: '<img id="xssProbe" src="x" onerror="window.__xss=1">Den', ver: '0.15<b>', leds: state.total, rgbw: false, on: true, bri: 128 });
        if (h === 'wled-nostate.local') return json(res, 200, { name: 'WLED', ver: '0.15', leds: state.total, rgbw: false });
        if (h === 'wled-off.local') return json(res, 200, { name: 'WLED', ver: '0.15', leds: state.total, rgbw: false, on: false, bri: 128 });
        return json(res, 200, { name: 'WLED', ver: '0.15', leds: state.total, rgbw: false, on: true, bri: 128 });
      }
      if (p === '/api/govee/discover') return json(res, 200, { devices: [{ name: 'Govee H61C3', ip: '192.0.2.60', host: '192.0.2.60', device: 'AA:BB:CC:DD:EE:FF:00:11' }] });
      if (p === '/api/govee/info') {
        state.goveeInfoCalls = (state.goveeInfoCalls || 0) + 1;
        if (url.searchParams.get('host') === '192.0.2.99') return json(res, 502, { error: 'The light at 192.0.2.99 did not answer. Check the address, and that LAN control is switched on for it in the Govee Home app.' });
        const sku = { '192.0.2.61': 'H61B5', '192.0.2.62': 'H9999' }[url.searchParams.get('host')] || 'H61C3';     // .61 a second tested model, .62 one that is not in the page's list
        return json(res, 200, { name: 'Govee ' + sku, sku, device: 'AA:BB:CC:DD:EE:FF:00:11', wifi: '1.06.24', on: false, bri: 14 });
      }
      if (p === '/api/wifi/scan') return json(res, 200, { networks: ['TestNet', 'Other'] });
      // releases: state.rel overrides what is answered
      if (p === '/api/update') return json(res, 200, Object.assign({ supported: opts.releases !== false, auto: !!(state.cfg.ota && state.cfg.ota.autoCheck), current: state.version || 'mock', available: null, state: 'idle', done: 0, size: 0, checkedAgoS: null, error: '' }, state.rel));
      if (p === '/api/ota') return json(res, 200, { enabled: !!(state.otaOn && state.otaPass), passSet: !!state.otaPass, version: state.version || 'mock', slot: 'app0', imageState: state.imagePending ? 'pending' : 'valid', maxBytes: 3342336, rolledBack: !!state.rolledBack, busy: false });
      res.writeHead(404); return res.end('nope');
    }
    if (req.method === 'POST' && p === '/api/ota') {       // the firmware upload: a raw body and the update password in a header, like the board
      const chunks = [];
      req.on('data', c => chunks.push(c));
      req.on('end', () => {
        const body = Buffer.concat(chunks);
        calls.push('POST /api/ota');
        state.lastUpload = { len: body.length, password: req.headers['x-update-password'], type: req.headers['content-type'] };
        if (!(state.otaOn && state.otaPass)) return json(res, 403, { error: 'Firmware updates are switched off. Set an update password and switch updates on in the setup page first.' });
        if (req.headers['x-update-password'] === undefined) return json(res, 401, { error: 'Enter the update password.' });
        if (req.headers['x-update-password'] !== state.otaPass) return json(res, 401, { error: 'Wrong update password.' });
        if (state.imagePending) return json(res, 400, { error: 'The firmware that is running has not been confirmed yet (a new firmware is checked for about a minute after it starts, so that a bad one can be undone). Try again in 30 seconds.' });
        if (body.length < 112) return json(res, 400, { error: 'That file is too small to be a firmware image.' });
        if (body[0] !== 0xE9) return json(res, 400, { error: 'That is not a firmware image (use the firmware .bin, not a merged or bootloader file).' });
        state.uploaded = body.length;
        return json(res, 200, { ok: true, restarting: true });
      });
      return;
    }
    if (req.method === 'POST') {
      if (!/application\/json/.test(req.headers['content-type'] || '')) return json(res, 400, { error: 'Content-Type must be application/json' });
      let body = '';
      req.on('data', c => body += c);
      req.on('end', () => {
        let d = {}; try { d = JSON.parse(body || '{}'); } catch (e) { return json(res, 400, { error: 'Invalid JSON' }); }
        calls.push('POST ' + p + (p.startsWith('/api/cal/') ? ' ' + body : ''));
        if (p === '/api/pagepass') {                         // like the board: changing it needs the current one
          if (state.pagePass && d.current !== state.pagePass) return json(res, 403, { error: 'The current page password is wrong.' });
          if (d.password && (d.password.length < 8 || d.password.length > 64)) return json(res, 403, { error: 'The page password must be 8 to 64 characters.' });
          state.pagePass = d.password || ''; state.cfg.security = { pagePass: !!state.pagePass };
          return json(res, 200, { ok: true });
        }
        if (state.pagePass && !['/api/usage', '/api/wifi', '/api/ota'].includes(p) && (req.headers['x-fwb-password'] || d.auth) !== state.pagePass) {
          state.authRefused = (state.authRefused || 0) + 1;
          return json(res, 401, { error: 'This setup page has a password. Type it to make changes.', auth: true });
        }
        if (p === '/api/update/check') { state.rel = state.relNext || { checkedAgoS: 5 }; return json(res, 200, {}); }
        if (p === '/api/update/install') {
          if (!(state.otaOn && state.otaPass)) return json(res, 403, { error: 'Firmware updates are switched off. Set an update password and switch updates on in the setup page first.' });
          if (d.password !== state.otaPass) return json(res, 401, { error: 'Wrong update password.' });
          state.installAsked = d.password;
          state.rel = { available: state.rel.available, state: 'installing', done: 400, size: 1000 };
          return json(res, 200, {});
        }
        if (p === '/api/targets' && state.refuseTargets) return json(res, 400, { error: state.refuseTargets });
        if (p === '/api/config') {
          if (d.revert) { state.reverts = (state.reverts || 0) + 1; return json(res, 200, state.cfg); }   // like the board: back to the saved settings
          state.lastConfigPost = d;
          const T = state.cfg.targets[d.target || 0];
          if (!T) return json(res, 400, { error: 'There is no target ' + ((d.target || 0) + 1) });
          if (d.name !== undefined) T.name = d.name;
          if (d.kind !== undefined) {         // like the board: a Govee light is found by IP address, has 1-60 segments and starts at 0
            if (d.kind !== 'wled' && d.kind !== 'govee') return json(res, 400, { error: 'The target type must be wled or govee' });
            T.kind = d.kind;
          }
          if (T.kind === 'govee' && d.wled) {
            const w = d.wled;
            if (typeof w.host === 'string' && w.host && !/^\d+\.\d+\.\d+\.\d+$/.test(w.host)) return json(res, 400, { error: 'A Govee light is addressed by its IP address (for example 192.168.1.60), not a name.' });
            if (w.count > 60) return json(res, 400, { error: 'A Govee light can have at most 60 segments' });
            if (w.brightness > 100 || w.brightness === 0) return json(res, 400, { error: 'Govee brightness must be -1 (leave it) or 1-100 percent' });
            d.wled = Object.assign({}, w, { start: 0 });
          }
          if (d.sharp !== undefined) T.sharp = Math.min(100, Math.max(0, d.sharp | 0));
          if (d.sat !== undefined) T.sat = Math.min(3, Math.max(0, +d.sat));
          if (d.linear !== undefined) T.linear = !!d.linear;
          if (Array.isArray(d.white) && d.white.length === 3) T.white = d.white.map(v => Math.min(1.5, Math.max(0.5, +v)));
          if (d.vivid !== undefined) T.vivid = !!d.vivid;
          if (d.darkOutside !== undefined) T.darkOutside = !!d.darkOutside;
          if (d.blur !== undefined) T.blur = Math.min(20, Math.max(0, d.blur | 0));
          if (d.enabled !== undefined) T.enabled = d.enabled;
          if (d.trim !== undefined) T.trim = d.trim;
          if (d.wled) {
            if (typeof d.wled.host === 'string') {   // like the board: a pasted URL is cleaned up ("HTTP://Wled-Test.local/" -> "wled-test.local")
              d = Object.assign({}, d, { wled: Object.assign({}, d.wled, { host: d.wled.host.trim().replace(/^https?:\/\//i, '').split(/[\/?#]/)[0].replace(/:80$/, '').replace(/\.+$/, '').toLowerCase() }) });
              if (!/^[A-Za-z0-9._-]*$/.test(d.wled.host)) return json(res, 400, { error: 'WLED address may only contain letters, digits, dots and dashes' });
            }
            Object.assign(T.wled, d.wled);
          }
          if (d.layout) Object.assign(T.layout, d.layout);
          if (d.box && d.box.host !== undefined) {            // like the board: the address of a single device, or empty for any box
            const h = String(d.box.host).trim(), a = h.split('.');
            const ok = h === '' || (/^(0|[1-9]\d{0,2})(\.(0|[1-9]\d{0,2})){3}$/.test(h) && a.every(x => +x <= 255) && +a[0] > 0 && +a[0] !== 127 && +a[0] < 224);
            if (!ok) return json(res, 400, { error: 'The Sync Box address must be an IP address like 192.168.1.10 (or empty to accept any box)' });
            state.cfg.box.host = h;
          }
          if (d.box && d.box.layout !== undefined) {          // like the board: where the box's zones look
            if (d.box.layout !== 'first' && d.box.layout !== 'newer') return json(res, 400, { error: 'box.layout must be first or newer' });
            state.cfg.box.layout = d.box.layout;
          }
          if (d.ota && !d.preview) {      // the same rules as the board: a first password is free, a change needs the current one, no switching on without one
            const o = d.ota;
            if (o.pass !== undefined) {
              if (typeof o.pass !== 'string' || o.pass.length < 8 || o.pass.length > 64) return json(res, 400, { error: 'The update password must be 8 to 64 characters (letters, digits, symbols or spaces).' });
              if (state.otaPass && o.currentPass !== state.otaPass) return json(res, 400, { error: 'The current update password is wrong.' });
              state.otaPass = o.pass;
            }
            if (o.enabled !== undefined) {
              if (o.enabled && !state.otaPass) return json(res, 400, { error: 'Set an update password first.' });
              state.otaOn = !!o.enabled;
            }
            if (o.autoCheck !== undefined) state.otaAuto = !!o.autoCheck;
            state.cfg.ota = { enabled: !!state.otaOn, passSet: !!state.otaPass, autoCheck: !!state.otaAuto };
          }
          ['look', 'box', 'relay', 'mqtt'].forEach(k => { if (d[k]) Object.assign(state.cfg[k], d[k]); });
          if (d.mqtt && d.mqtt.pass !== undefined) { state.mqttPass = d.mqtt.pass; state.cfg.mqtt.passSet = d.mqtt.pass !== ''; delete state.cfg.mqtt.pass; }
          return json(res, 200, state.cfg);
        }
        if (p === '/api/targets') {
          state.lastTargetsPost = d;
          if (d.action === 'add') {
            if (state.cfg.targets.length >= 4) return json(res, 400, { error: 'There can be at most 4 targets' });
            state.cfg.targets.push(newTarget(state.cfg.targets.length));
          } else if (d.action === 'remove') {
            if (state.cfg.targets.length <= 1) return json(res, 400, { error: 'At least one target is needed' });
            if (!(d.index >= 0 && d.index < state.cfg.targets.length)) return json(res, 400, { error: 'There is no target ' + (d.index + 1) });
            state.cfg.targets.splice(d.index, 1);
          } else return json(res, 400, { error: 'action must be add or remove' });
          alias();
          return json(res, 200, state.cfg);
        }
        if (p === '/api/usage') {         // the picture map for settings that are being edited: nothing is stored
          state.lastUsagePost = d;
          const T = state.cfg.targets[d.target || 0];
          if (!T) return json(res, 400, { error: 'There is no target ' + ((d.target || 0) + 1) });
          const w = Object.assign({}, T.wled, d.wled || {}), l = Object.assign({}, T.layout, d.layout || {});
          if (w.count > 1000) return json(res, 400, { error: 'A target can have at most 1000 LEDs' });
          return json(res, 200, { leds: w.count | 0, zones: usageOf(w, l, d.sharp !== undefined ? d.sharp : T.sharp) });
        }
        if (p === '/api/export') {     // like the firmware: settings + calibrated tables; never Wi-Fi; the MQTT password only on request
          const cfg = JSON.parse(JSON.stringify(state.cfg)); delete cfg.wled; delete cfg.layout; delete cfg.mqtt.passSet; delete cfg.ota;
          cfg.targets.forEach(t => { delete t.layout.hasTable; delete t.usage; });
          if (d.secrets && state.mqttPass) cfg.mqtt.pass = state.mqttPass;
          const tables = Object.keys(state.maps).map(k => ({ target: +k, start: state.maps[k].start, count: state.maps[k].count, hex: state.maps[k].hex }));
          return json(res, 200, { format: 'fancy2wled-config', version: 2, firmware: 'mock', config: cfg, tables });
        }
        if (p === '/api/import') {
          if (d.format !== 'fancy2wled-config') return json(res, 400, { error: 'This is not a Fancy2WLED config file.' });
          if (!(d.version >= 1)) return json(res, 400, { error: 'This config file has no version number.' });
          if (d.version > 2) return json(res, 400, { error: 'This config file was made by a newer version of Fancy2WLED. Update this board first.' });
          if (!d.config) return json(res, 400, { error: 'The config file has no settings in it.' });
          state.imported = d;
          const c = d.config;
          if (c.targets) {
            while (state.cfg.targets.length < c.targets.length) state.cfg.targets.push(newTarget(state.cfg.targets.length));
            state.cfg.targets.length = c.targets.length;
            c.targets.forEach((t, i) => { const T = state.cfg.targets[i]; ['name', 'enabled', 'trim'].forEach(k => { if (t[k] !== undefined) T[k] = t[k]; }); Object.assign(T.wled, t.wled || {}); Object.assign(T.layout, t.layout || {}); });
          } else {                      // a file from before several targets: it describes target 0
            Object.assign(state.cfg.targets[0].wled, c.wled || {}); Object.assign(state.cfg.targets[0].layout, c.layout || {});
          }
          const tables = d.tables || (d.table ? [Object.assign({ target: 0 }, d.table)] : []);
          tables.forEach(t => { state.maps[t.target || 0] = t; state.cfg.targets[t.target || 0].layout.hasTable = true; });
          ['look', 'box', 'relay', 'mqtt'].forEach(k => { if (c[k]) Object.assign(state.cfg[k], c[k]); });
          if (c.mqtt && c.mqtt.pass !== undefined) { state.mqttPass = c.mqtt.pass; state.cfg.mqtt.passSet = c.mqtt.pass !== ''; delete state.cfg.mqtt.pass; }
          alias();
          return json(res, 200, state.cfg);
        }
        if (p === '/api/test') { state.test = d; return json(res, 200, { ok: true }); }
        if (p === '/api/zonemark') { state.zoneMark = d; state.zoneMarks = (state.zoneMarks || 0) + 1; return json(res, 200, { ok: true, leds: d.seconds > 0 ? 15 : 0, targets: d.seconds > 0 ? [15, 0, 0, 0] : [0, 0, 0, 0] }); }
        if (p === '/api/mark') { state.mark = d; state.marks = (state.marks || 0) + 1; return json(res, 200, { ok: true }); }
        if (p === '/api/cal/begin') {
          const tg = state.cfg.targets[d.target || 0];
          state.calBegin = d;
          state.calActive = true;
          return json(res, 200, { total: tg && tg.kind === 'govee' ? tg.wled.count : state.total });     // a Govee light: its number of segments
        }
        if (p === '/api/cal/led') { state.calLed = d; state.calLeds = (state.calLeds || 0) + 1; return json(res, 200, { ok: true }); }
        if (p === '/api/cal/end') { state.calActive = false; return json(res, 200, { ok: true }); }
        return json(res, 200, { ok: true });
      });
      return;
    }
    res.writeHead(405); res.end();
  });
  return { server, calls, state };
}

if (require.main === module) {
  const port = +(process.argv[2] || 8099);
  const dev = createDevice();
  dev.server.listen(port, () => console.log('mock relay on http://localhost:' + port + '/'));
}
module.exports = { createDevice };
