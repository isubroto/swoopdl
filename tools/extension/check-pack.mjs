// Checks what tools/extension/pack.ps1 built (target/extension) before it is uploaded:
//   node tools/extension/check-pack.mjs
// Each package carries the app's version and every file its manifest names; the unpacked copy's
// key gives the ID the native host serves (crates/ipc/src/extension.rs); the Chrome Web Store's
// copy has no key; Firefox's has its add-on ID; Safari's (a folder, tools/safari builds it into the
// app) asks for nothing Safari lacks.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";

const root = new URL("../../", import.meta.url);
const out = new URL("target/extension/", root);
const cargo = readFileSync(new URL("Cargo.toml", root), "utf8");
const version = cargo.match(/^version\s*=\s*"([^"]+)"/m)[1];
const ipc = readFileSync(new URL("crates/ipc/src/extension.rs", root), "utf8");
const unpackedId = ipc.match(/UNPACKED_ID: &str = "([a-p]{32})"/)[1];
const offlineId = ipc.match(/OFFLINE_CRX_ID: &str = "([a-p]{32})"/)[1];
const firefoxId = ipc.match(/FIREFOX_ID: &str = "([^"]+)"/)[1];

// A Chromium extension's ID: the first 32 hex digits of SHA-256 of its public key, 0-f as a-p.
const idOf = (key) =>
  [...createHash("sha256").update(Buffer.from(key, "base64")).digest("hex").slice(0, 32)]
    .map((c) => String.fromCharCode(97 + parseInt(c, 16)))
    .join("");

for (const kind of ["chromium", "chrome-store", "firefox", "safari"]) {
  const dir = new URL(`${kind}/`, out);
  const m = JSON.parse(readFileSync(new URL("manifest.json", dir), "utf8"));
  assert.equal(m.version, version, `${kind}: the app's version`);
  const files = [
    m.background.service_worker,
    ...(m.background.scripts || []),
    m.action && m.action.default_popup,
    ...Object.values(m.icons),
    ...m.content_scripts.flatMap((c) => c.js),
  ].filter(Boolean);
  for (const f of files) assert.ok(existsSync(new URL(f, dir)), `${kind}: ${f} is there`);
  assert.ok(existsSync(new URL("_locales/en/messages.json", dir)), `${kind}: English texts`);
  if (kind === "chromium") assert.equal(idOf(m.key), unpackedId, "the key gives the ID the host serves");
  if (kind === "chrome-store") {
    assert.equal(m.key, undefined, "the store signs it with its own key");
    const video = m.content_scripts.find((c) => c.js.includes("video.js"));
    assert.ok(video && !(video.exclude_matches || []).length, "the video button runs everywhere, YouTube included");
  }
  if (kind === "firefox") assert.equal(m.browser_specific_settings.gecko.id, firefoxId);
  if (kind === "safari") {
    // page.js tells Safari by this; Safari has no downloads or proxy API to ask permission for.
    assert.ok(m.browser_specific_settings.safari, "page.js knows Safari by its manifest");
    for (const p of ["downloads", "proxy", "webRequestBlocking", "declarativeNetRequestWithHostAccess"]) {
      assert.ok(!(m.permissions || []).includes(p), `Safari: no ${p}`);
    }
    assert.ok(m.permissions.includes("nativeMessaging"), "Safari: the app extension is reached by native messaging");
  }
}
for (const zip of ["sdl-chromium.zip", "sdl-firefox.xpi", "sdl-safari.zip", "sdl-chrome-store.zip"]) {
  assert.ok(existsSync(new URL(zip, out)), zip);
}
const bundle = new URL("bundle/", out);
for (const file of ["chromium/manifest.json", "firefox/manifest.json", "safari/manifest.json", "sdl-chromium.zip", "sdl-firefox.xpi", "sdl-safari.zip", "install-local.ps1", "install-local.sh", "README.txt", "Set up browser extension.command"]) {
  assert.ok(existsSync(new URL(file, bundle)), `offline bundle: ${file}`);
}
const offlineKey = readFileSync(new URL("extension/chromium-offline-public-key.txt", root), "utf8").trim();
assert.equal(idOf(offlineKey), offlineId, "offline CRX key matches the native host's allowed ID");
const setup = readFileSync(new URL("install-local.ps1", bundle), "utf8");
assert.ok(setup.includes(`$expectedChromeId = '${unpackedId}'`), "Windows setup checks the unpacked Chromium identity");
assert.ok(setup.includes(`$expectedOfflineId = '${offlineId}'`), "Windows setup checks the offline CRX identity");
const crx = new URL("sdl-chromium.crx", bundle);
if (existsSync(crx)) {
  const packed = readFileSync(crx);
  assert.equal(packed.toString("ascii", 0, 4), "Cr24");
  assert.equal(packed.readUInt32LE(4), 3);
  const headerEnd = 12 + packed.readUInt32LE(8);
  assert.ok(packed.subarray(12, headerEnd).includes(Buffer.from(offlineKey, "base64")));
  assert.equal(packed.toString("binary", headerEnd, headerEnd + 4), "PK\x03\x04");
  assert.deepEqual(packed, readFileSync(new URL("sdl-chromium.crx", out)));
} else if (process.env.SDL_CRX_KEY) {
  assert.fail("CRX missing from bundle despite configured project signing key");
}
const bundledChromium = JSON.parse(readFileSync(new URL("chromium/manifest.json", bundle), "utf8"));
assert.equal(bundledChromium.version, version);
assert.equal(idOf(bundledChromium.key), unpackedId, "offline bundle uses the unpacked Chromium identity");
assert.ok(existsSync(new URL("sdl-local.zip", out)), "offline bundle archive");
for (const dir of process.argv.slice(2)) {
  const release = join(dir, "extension");
  const bundlePath = fileURLToPath(bundle);
  for (const file of readdirSync(bundlePath, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile())) {
    const src = join(file.parentPath, file.name);
    const name = relative(bundlePath, src);
    assert.deepEqual(readFileSync(join(release, name)), readFileSync(src), `release: ${name}`);
  }
  assert.deepEqual(readFileSync(join(release, "sdl-local.zip")), readFileSync(new URL("sdl-local.zip", out)));
  assert.equal(existsSync(join(release, "sdl-chromium.crx")), existsSync(crx), "release has the current CRX");
}
console.log(`packages and offline bundle ok (version ${version}, unpacked ID ${unpackedId})`);
