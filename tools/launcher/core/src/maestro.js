// The JavaScript of Maestro flows (core maestro.rs), run by Node: a request per line on stdin ({script, file, dir, env,
// copied}), an answer per line on stdout ({value, log} or {error, log}). As Maestro's engine: one context for the whole
// flow (`output` lives on), each script's own variables in a scope of its own, an undeclared name is undefined.
const vm = require('vm');
const { spawnSync } = require('child_process');

// Maestro's http is synchronous: the request is made by a Node of its own
const FETCH = `(async () => {
  const fs = require('fs'), path = require('path');
  const q = JSON.parse(fs.readFileSync(0, 'utf8'));
  let body = q.body;
  if (q.form) {
    body = new FormData();
    for (const [k, v] of Object.entries(q.form)) {
      if (v && v.filePath) {
        const f = path.resolve(q.dir || '.', v.filePath);
        body.append(k, new Blob([fs.readFileSync(f)], { type: v.mediaType || '' }), path.basename(f));
      } else body.append(k, String(v));
    }
  }
  const r = await fetch(q.url, { method: q.method, headers: q.headers, body });
  console.log(JSON.stringify({ ok: r.ok, status: r.status, body: await r.text(), headers: Object.fromEntries(r.headers) }));
})().catch(e => { console.error(String((e && e.cause) || e)); process.exit(1); });`;

let dir = null;
function http(method, url, p) {
  p = p || {};
  const q = { url, dir, method: method || p.method || 'GET', headers: p.headers || {}, body: p.body, form: p.multipartForm };
  const r = spawnSync(process.execPath, ['-e', FETCH], { input: JSON.stringify(q), encoding: 'utf8', timeout: 300000, maxBuffer: 1 << 28 });
  if (r.status !== 0) throw new Error(`http ${q.method} ${url}: ${(r.stderr || String(r.error || 'timed out')).trim()}`);
  return r.stdout;
}

let log = [];
const context = vm.createContext({ __http: http, __log: s => log.push(s) });
const run = vm.runInContext(
  `(() => {
  const http = __http, say = __log;
  delete globalThis.__http;
  delete globalThis.__log;
  const call = m => (url, p) => JSON.parse(http(m, url, p));
  const print = (...a) => say(a.map(x => (typeof x === 'string' ? x : JSON.stringify(x))).join(' '));
  const fixed = {
    output: {},
    maestro: {},
    json: t => JSON.parse(t),
    relativePoint: (x, y) => Math.ceil(x * 100) + '%,' + Math.ceil(y * 100) + '%',
    http: { get: call('GET'), post: call('POST'), put: call('PUT'), delete: call('DELETE'), request: call(null) },
    console: { log: print, info: print, warn: print, error: print },
    get faker() { throw new Error('faker is not available in x86Sim'); },
  };
  return (script, env, maestro) => {
    Object.assign(fixed.maestro, maestro);
    const own = { ...env };
    const scope = new Proxy(own, {
      has: (_, k) => typeof k === 'string' && k !== 'eval' && k !== '__script',
      get: (_, k) => (typeof k !== 'string' ? undefined : k in fixed ? fixed[k] : Object.hasOwn(own, k) ? own[k] : globalThis[k]),
      set: (_, k, v) => ((own[k] = v), true),
    });
    // sloppy around (for with), strict inside: the script's var and function stay its own
    return String(Function('scope', '__script', 'with (scope) { return eval(__script) }')(scope, '"use strict";' + script));
  };
})()`,
  context,
);

require('readline')
  .createInterface({ input: process.stdin })
  .on('line', line => {
    const q = JSON.parse(line);
    dir = q.dir;
    log = [];
    let a;
    try {
      a = { value: run(q.script, q.env, { platform: 'ios', copiedText: q.copied ?? undefined }) };
    } catch (e) {
      a = { error: String(e) };
    }
    process.stdout.write(JSON.stringify({ ...a, log }) + '\n');
  });
