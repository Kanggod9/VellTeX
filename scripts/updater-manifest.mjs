// Builds `latest.json`, the update manifest the in-app updater reads (src-tauri/src/updates.rs),
// from a release's assets and their `.sig` files, after checking every signature against the
// public key in src-tauri/tauri.conf.json. Run by the publish job of .github/workflows/release.yml:
//
//   node scripts/updater-manifest.mjs --version 0.1.6 --base-url <download URL of the tag> \
//     --dir <folder with the assets and .sig files> --out latest.json
//
// Signatures are minisign signatures (what `tauri signer` writes), checked here with Node's own
// Ed25519 so that a key mix-up fails the release instead of every user's update.
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** Which `platforms` keys of the manifest each release asset serves (the updater looks up `{os}-{arch}-{installer}`, then `{os}-{arch}`). */
export const PLATFORM_RULES = [
  { pattern: /_x64-setup\.exe$/, keys: ["windows-x86_64-nsis", "windows-x86_64"] },
  { pattern: /_x64_[A-Za-z-]+\.msi$/, keys: ["windows-x86_64-msi"] },
  { pattern: /-windows-x64-portable\.zip$/, keys: ["windows-x86_64-portable"] },
  { pattern: /_aarch64\.app\.tar\.gz$/, keys: ["darwin-aarch64-app", "darwin-aarch64"] },
  { pattern: /_x64\.app\.tar\.gz$/, keys: ["darwin-x86_64-app", "darwin-x86_64"] },
  { pattern: /_amd64\.AppImage$/, keys: ["linux-x86_64-appimage", "linux-x86_64"] },
  { pattern: /_amd64\.deb$/, keys: ["linux-x86_64-deb"] },
  { pattern: /\.x86_64\.rpm$/, keys: ["linux-x86_64-rpm"] },
];

const b64 = (s) => Buffer.from(s.trim(), "base64");
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

/** The minisign public key inside the base64 `pubkey` of tauri.conf.json. */
export function parsePublicKey(configPubkey) {
  const text = b64(configPubkey).toString("utf8");
  const line = text.split(/\r?\n/).find((l) => l.trim() && !l.startsWith("untrusted comment:"));
  const raw = line ? b64(line) : Buffer.alloc(0);
  if (raw.length !== 42 || raw.subarray(0, 2).toString("latin1") !== "Ed") {
    throw new Error("not a minisign public key (expected what `tauri signer generate` writes to the .pub file)");
  }
  return { keyId: raw.subarray(2, 10), key: createPublicKey({ key: Buffer.concat([ED25519_SPKI_PREFIX, raw.subarray(10)]), format: "der", type: "spki" }) };
}

/** The fields of a signature's trusted comment (`timestamp:…\tfile:…\tversion:…`). */
function trustedFields(comment) {
  const out = {};
  for (const f of comment.split("\t")) {
    const i = f.indexOf(":");
    const k = i < 0 ? f : f.slice(0, i);
    const v = i < 0 ? "" : f.slice(i + 1);
    if (k === "version" && k in out) {
      throw new Error("duplicate version field in trusted comment");
    }
    if (!(k in out)) out[k] = v;
  }
  return out;
}

/**
 * Check a `.sig` (base64, as `tauri signer sign` writes it) over `data`. Throws unless the
 * signature is from `configPubkey` and, when `version` is given, was made for that version.
 */
export function verifySignature(data, sigBase64, configPubkey, version) {
  const pub = parsePublicKey(configPubkey);
  const lines = b64(sigBase64).toString("utf8").split(/\r?\n/);
  if (lines.length < 4 || !lines[0].startsWith("untrusted comment: ") || !lines[2].startsWith("trusted comment: ")) {
    throw new Error("malformed signature file");
  }
  const sig = b64(lines[1]);
  if (sig.length !== 74) throw new Error("malformed signature");
  const alg = sig.subarray(0, 2).toString("latin1");
  if (!sig.subarray(2, 10).equals(pub.keyId)) throw new Error("signed with a different key than the public key in tauri.conf.json");
  const message = alg === "ED" ? createHash("blake2b512").update(data).digest() : alg === "Ed" ? data : null;
  if (!message) throw new Error(`unknown signature algorithm ${JSON.stringify(alg)}`);
  if (!verify(null, message, pub.key, sig.subarray(10))) throw new Error("signature does not match the file");
  const comment = lines[2].slice("trusted comment: ".length);
  if (!verify(null, Buffer.concat([sig.subarray(10), Buffer.from(comment, "utf8")]), pub.key, b64(lines[3]))) {
    throw new Error("the trusted comment of the signature was altered");
  }
  const signed = trustedFields(comment).version;
  if (version !== undefined && signed !== version) {
    throw new Error(signed ? `signed for version ${signed}, not ${version}` : "the signature names no version (sign with --app-version)");
  }
  return { comment };
}

/** The "What's new" section of the release notes (without its heading), or all of them. */
export function whatsNew(markdown) {
  const m = /^#{2,3}\s+What's new[^\n]*\n([\s\S]*?)(?=^#{1,3}\s|(?![\s\S]))/m.exec(markdown);
  return (m ? m[1] : markdown).trim();
}

/**
 * The manifest for `assets` ([{ name, signature }]). Every rule in PLATFORM_RULES must match
 * exactly one asset, so a release that lost an installer is not published with a hole in it.
 */
export function buildManifest({ version, notes, pubDate, baseUrl, assets }) {
  const platforms = {};
  for (const rule of PLATFORM_RULES) {
    const hits = assets.filter((a) => rule.pattern.test(a.name));
    if (hits.length !== 1) throw new Error(`expected one release asset matching ${rule.pattern}, found ${hits.length}${hits.length ? `: ${hits.map((h) => h.name).join(", ")}` : ""}`);
    const [asset] = hits;
    if (!asset.signature) throw new Error(`${asset.name} has no .sig file`);
    for (const key of rule.keys) {
      platforms[key] = { signature: asset.signature.trim(), url: `${baseUrl.replace(/\/+$/, "")}/${encodeURIComponent(asset.name)}` };
    }
  }
  return { version, notes, pub_date: pubDate, platforms };
}

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const m = /^--([a-z-]+)$/.exec(argv[i]);
    if (!m || i + 1 >= argv.length) throw new Error(`bad argument ${argv[i]}`);
    out[m[1]] = argv[++i];
  }
  return out;
}

function main() {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const args = parseArgs(process.argv.slice(2));
  for (const k of ["version", "base-url", "dir", "out"]) if (!args[k]) throw new Error(`--${k} is required`);
  const config = JSON.parse(readFileSync(resolve(root, args.config ?? "src-tauri/tauri.conf.json"), "utf8"));
  const pubkey = config?.plugins?.updater?.pubkey;
  if (!pubkey) throw new Error("tauri.conf.json has no plugins.updater.pubkey");
  const names = readdirSync(args.dir);
  const assets = [];
  for (const name of names) {
    if (name.endsWith(".sig") || !PLATFORM_RULES.some((r) => r.pattern.test(name))) continue;
    const sigName = `${name}.sig`;
    const signature = names.includes(sigName) ? readFileSync(join(args.dir, sigName), "utf8") : null;
    if (signature) {
      try {
        verifySignature(readFileSync(join(args.dir, name)), signature, pubkey, args.version);
      } catch (e) {
        throw new Error(`${name}: ${e.message}`);
      }
      console.log(`verified ${name}`);
    }
    assets.push({ name, signature });
  }
  const notes = whatsNew(readFileSync(resolve(root, args.notes ?? ".github/release-notes.md"), "utf8"));
  const manifest = buildManifest({ version: args.version, notes, pubDate: new Date().toISOString(), baseUrl: args["base-url"], assets });
  writeFileSync(args.out, `${JSON.stringify(manifest, null, 2)}\n`);
  console.log(`wrote ${args.out}: ${Object.keys(manifest.platforms).join(", ")}`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (e) {
    console.error(`::error::${e.message}`);
    process.exit(1);
  }
}
