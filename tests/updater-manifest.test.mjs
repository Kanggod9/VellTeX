// The update manifest builder and signature check used by the release workflow (scripts/updater-manifest.mjs).
import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { buildManifest, parsePublicKey, PLATFORM_RULES, verifySignature, whatsNew } from "../scripts/updater-manifest.mjs";

/** A minisign key pair in the format `tauri signer generate` writes (public key as in tauri.conf.json). */
function keyPair() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const raw = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url");
  const keyId = randomBytes(8);
  const pubText = `untrusted comment: minisign public key: ${keyId.toString("hex").toUpperCase()}\n${Buffer.concat([Buffer.from("Ed"), keyId, raw]).toString("base64")}\n`;
  return { privateKey, keyId, pubkey: Buffer.from(pubText).toString("base64") };
}

/** A `.sig` file as `tauri signer sign --app-version` writes it. */
function signFile(kp, data, { version, file = "app.bin", alg = "ED" } = {}) {
  const message = alg === "ED" ? createHash("blake2b512").update(data).digest() : data;
  const sig = sign(null, message, kp.privateKey);
  const comment = `timestamp:1700000000\tfile:${file}${version ? `\tversion:${version}` : ""}`;
  const global = sign(null, Buffer.concat([sig, Buffer.from(comment)]), kp.privateKey);
  const text = `untrusted comment: signature from tauri secret key\n${Buffer.concat([Buffer.from(alg), kp.keyId, sig]).toString("base64")}\ntrusted comment: ${comment}\n${global.toString("base64")}\n`;
  return Buffer.from(text).toString("base64");
}

test("signatures from the release key are accepted", () => {
  const kp = keyPair();
  const data = Buffer.from("installer bytes");
  verifySignature(data, signFile(kp, data, { version: "1.2.3" }), kp.pubkey, "1.2.3");
  verifySignature(data, signFile(kp, data, { version: "1.2.3", alg: "Ed" }), kp.pubkey, "1.2.3");
});

test("tampered files, other keys and other versions are refused", () => {
  const kp = keyPair();
  const other = keyPair();
  const data = Buffer.from("installer bytes");
  const sig = signFile(kp, data, { version: "1.2.3" });
  assert.throws(() => verifySignature(Buffer.from("installer bytez"), sig, kp.pubkey, "1.2.3"), /does not match the file/);
  assert.throws(() => verifySignature(data, sig, other.pubkey, "1.2.3"), /different key/);
  assert.throws(() => verifySignature(data, sig, kp.pubkey, "1.2.4"), /signed for version 1\.2\.3/);
  assert.throws(() => verifySignature(data, signFile(kp, data), kp.pubkey, "1.2.3"), /names no version/);
  // Changing the trusted comment (e.g. the version) breaks the global signature.
  const text = Buffer.from(sig, "base64").toString().replace("version:1.2.3", "version:1.2.4");
  assert.throws(() => verifySignature(data, Buffer.from(text).toString("base64"), kp.pubkey, "1.2.4"), /altered/);
  // Missing "untrusted comment: " header is refused.
  const badHeader = Buffer.from(sig, "base64").toString().replace("untrusted comment: ", "bogus: ");
  assert.throws(() => verifySignature(data, Buffer.from(badHeader).toString("base64"), kp.pubkey, "1.2.3"), /malformed signature file/);
  // Duplicate version: fields in trusted comment are refused even if validly signed.
  const message = createHash("blake2b512").update(data).digest();
  const rawSig = sign(null, message, kp.privateKey);
  const dupComment = "timestamp:1700000000\tfile:app.bin\tversion:1.2.3\tversion:9.9.9";
  const dupGlobal = sign(null, Buffer.concat([rawSig, Buffer.from(dupComment)]), kp.privateKey);
  const dupSig = Buffer.from(
    `untrusted comment: signature from tauri secret key\n${Buffer.concat([Buffer.from("ED"), kp.keyId, rawSig]).toString("base64")}\ntrusted comment: ${dupComment}\n${dupGlobal.toString("base64")}\n`,
  ).toString("base64");
  assert.throws(() => verifySignature(data, dupSig, kp.pubkey, "1.2.3"), /duplicate version/);
});

test("the public key must be a minisign key", () => {
  assert.throws(() => parsePublicKey("RELEASE_SIGNING_PUBLIC_KEY_NOT_SET"), /not a minisign public key/);
  assert.ok(parsePublicKey(keyPair().pubkey).keyId.length === 8);
});

const ASSETS = [
  "VellTeX_1.2.3_x64-setup.exe",
  "VellTeX_1.2.3_x64_en-US.msi",
  "VellTeX-1.2.3-windows-x64-portable.zip",
  "VellTeX_aarch64.app.tar.gz",
  "VellTeX_x64.app.tar.gz",
  "VellTeX_1.2.3_amd64.AppImage",
  "VellTeX_1.2.3_amd64.deb",
  "VellTeX-1.2.3-1.x86_64.rpm",
];

test("the manifest covers every platform and installer", () => {
  const assets = [...ASSETS.map((name) => ({ name, signature: `sig of ${name}\n` })), { name: "VellTeX_1.2.3_aarch64.dmg", signature: null }];
  const m = buildManifest({ version: "1.2.3", notes: "notes", pubDate: "2026-01-02T03:04:05.000Z", baseUrl: "https://github.com/o/r/releases/download/v1.2.3/", assets });
  assert.equal(m.version, "1.2.3");
  assert.deepEqual(Object.keys(m.platforms).sort(), PLATFORM_RULES.flatMap((r) => r.keys).sort());
  assert.equal(m.platforms["windows-x86_64-nsis"].url, "https://github.com/o/r/releases/download/v1.2.3/VellTeX_1.2.3_x64-setup.exe");
  assert.equal(m.platforms["windows-x86_64"].url, m.platforms["windows-x86_64-nsis"].url);
  assert.equal(m.platforms["windows-x86_64-portable"].signature, "sig of VellTeX-1.2.3-windows-x64-portable.zip");
  assert.match(m.platforms["darwin-aarch64-app"].url, /VellTeX_aarch64\.app\.tar\.gz$/);
  assert.match(m.platforms["linux-x86_64-rpm"].url, /VellTeX-1\.2\.3-1\.x86_64\.rpm$/);
});

test("a release missing an installer or a signature is not given a manifest", () => {
  const all = ASSETS.map((name) => ({ name, signature: "sig" }));
  const args = { version: "1.2.3", notes: "", pubDate: "", baseUrl: "https://x" };
  assert.throws(() => buildManifest({ ...args, assets: all.filter((a) => !a.name.endsWith(".deb")) }), /_amd64\\\.deb/);
  assert.throws(() => buildManifest({ ...args, assets: all.map((a) => (a.name.endsWith(".msi") ? { ...a, signature: null } : a)) }), /no \.sig/);
});

test("the notes are the What's new section of the release notes", () => {
  const md = "**VellTeX** is an editor.\n\n### What's new in 1.2.3\n\n* **Updates:** in the app.\n* Faster.\n\n### Downloads\n\n| a | b |\n";
  assert.equal(whatsNew(md), "* **Updates:** in the app.\n* Faster.");
  assert.equal(whatsNew("no sections"), "no sections");
  // The real release notes have the section the manifest needs.
  assert.ok(whatsNew(readFileSync(new URL("../.github/release-notes.md", import.meta.url), "utf8")).startsWith("*"));
});
