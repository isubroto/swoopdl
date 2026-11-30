// Chromium packs and signs the CRX. Validate its identity before invoking the browser.
import { spawnSync } from 'node:child_process';
import { createPrivateKey, createPublicKey } from 'node:crypto';
import { cpSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';

const [browser, folder, keyFile, output, offlinePublicKey] = process.argv.slice(2);
let staging;
const outputDir = dirname(resolve(output));
try {
  const root = resolve(folder);
  const keyPath = resolve(keyFile);
  const manifest = JSON.parse(readFileSync(join(root, 'manifest.json'), 'utf8'));
  const key = createPrivateKey(readFileSync(keyPath));
  const publicKey = createPublicKey(key).export({ type: 'spki', format: 'der' });
  const packedKey = offlinePublicKey ? readFileSync(offlinePublicKey, 'utf8').trim() : manifest.key;
  if (key.asymmetricKeyType !== 'rsa' || !packedKey || !publicKey.equals(Buffer.from(packedKey, 'base64'))) {
    throw new Error('CRX key does not match the Chromium extension ID trusted by the native host.');
  }
  staging = mkdtempSync(join(outputDir, '.crx-'));
  const content = join(staging, 'extension');
  cpSync(root, content, { recursive: true });
  manifest.key = packedKey;
  writeFileSync(join(content, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
  const packed = `${content}.crx`;
  const result = spawnSync(resolve(browser), [`--pack-extension=${content}`, `--pack-extension-key=${keyPath}`], {
    windowsHide: true, encoding: 'utf8', timeout: 30_000,
  });
  if (result.error || result.status !== 0) throw new Error(result.error?.message ?? 'Chromium could not pack the extension.');
  const crx = readFileSync(packed);
  if (crx.length < 12 || crx.toString('ascii', 0, 4) !== 'Cr24' || crx.readUInt32LE(4) !== 3) {
    throw new Error('Chromium did not produce a CRX3 package.');
  }
  renameSync(packed, resolve(output));
  console.log(`Built ${output}`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
} finally {
  if (staging && dirname(staging) === outputDir && staging.startsWith(`${outputDir}${sep}.crx-`)) {
    rmSync(staging, { recursive: true, force: true });
  }
}
