// Writes latest.json, the Tauri app's update feed, for the Windows installer in --dir, after
// checking its .sig against the app's updater key: a feed installs reject breaks every update.
// Options are parsed below; usage is in docs/operations/03_release.md.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeUtil from "node:util";

const TAURI_CONFIG = NodePath.resolve(
  import.meta.dirname,
  "../../apps/desktop-tauri/src-tauri/tauri.conf.json",
);
// The DER prefix that turns 32 raw bytes into an Ed25519 SubjectPublicKeyInfo.
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

const fail = (message) => {
  console.error(`::error::${message}`);
  process.exit(1);
};

const { values: args } = NodeUtil.parseArgs({
  options: {
    dir: { type: "string" },
    version: { type: "string" },
    tag: { type: "string" },
    repository: { type: "string" },
    "notes-file": { type: "string" },
    out: { type: "string" },
    pubkey: { type: "string" },
    "download-url-base": { type: "string" },
  },
});

const version = args.version ?? fail("--version is required.");
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) fail(`'${version}' is not a version.`);
const dir = args.dir ?? fail("--dir is required.");
const tag = args.tag ?? `v${version}`;
const repository = args.repository ?? process.env.GITHUB_REPOSITORY;

const config = JSON.parse(NodeFS.readFileSync(TAURI_CONFIG, "utf8"));
const updater = config.plugins?.updater ?? fail("tauri.conf.json configures no updater.");
if (repository) {
  const feed = `https://github.com/${repository}/releases/latest/download/latest.json`;
  if (!updater.endpoints?.includes(feed)) {
    fail(`The app reads its updates from ${updater.endpoints}, not from ${feed}.`);
  }
}

const installerName = `${config.productName}_${version}_x64-setup.exe`;
const installerPath = NodePath.join(dir, installerName);
if (!NodeFS.existsSync(installerPath)) fail(`${installerPath} is missing.`);
if (!NodeFS.existsSync(`${installerPath}.sig`)) {
  fail(`${installerPath}.sig is missing: the build had no TAURI_SIGNING_PRIVATE_KEY.`);
}
const signature = NodeFS.readFileSync(`${installerPath}.sig`, "utf8").trim();

// Tauri keys and signatures are minisign files, base64-encoded once more.
const minisignLines = (base64) =>
  Buffer.from(base64, "base64")
    .toString("utf8")
    .split(/\r?\n/)
    .filter((line) => line.length > 0);

const verify = (publicKeyBase64) => {
  const keyBytes = Buffer.from(minisignLines(publicKeyBase64)[1] ?? "", "base64");
  if (keyBytes.length !== 42) fail("The updater public key is not a minisign key.");
  const [, signatureLine, trustedLine, globalLine] = minisignLines(signature);
  const signatureBytes = Buffer.from(signatureLine ?? "", "base64");
  if (signatureBytes.length !== 74 || !trustedLine?.startsWith("trusted comment: ")) {
    fail(`${installerName}.sig is not a minisign signature.`);
  }
  const keyId = (bytes) => Buffer.from(bytes.subarray(2, 10)).reverse().toString("hex");
  if (keyId(keyBytes) !== keyId(signatureBytes)) {
    fail(
      `${installerName} is signed with key ${keyId(signatureBytes).toUpperCase()}, but the app ` +
        `trusts key ${keyId(keyBytes).toUpperCase()}. TAURI_SIGNING_PRIVATE_KEY is not the app's key.`,
    );
  }
  const publicKey = NodeCrypto.createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, keyBytes.subarray(10)]),
    format: "der",
    type: "spki",
  });
  const algorithm = signatureBytes.subarray(0, 2).toString("latin1");
  const installer = NodeFS.readFileSync(installerPath);
  const signed =
    algorithm === "ED" ? NodeCrypto.createHash("blake2b512").update(installer).digest() : installer;
  const rawSignature = signatureBytes.subarray(10);
  if (!NodeCrypto.verify(null, signed, publicKey, rawSignature)) {
    fail(`The signature in ${installerName}.sig does not match the installer.`);
  }
  const trustedComment = Buffer.from(trustedLine.slice("trusted comment: ".length), "utf8");
  const globalSignature = Buffer.from(globalLine ?? "", "base64");
  if (
    !NodeCrypto.verify(
      null,
      Buffer.concat([rawSignature, trustedComment]),
      publicKey,
      globalSignature,
    )
  ) {
    fail(`The trusted comment in ${installerName}.sig is not signed.`);
  }
  console.log(`${installerName}.sig verifies with updater key ${keyId(keyBytes).toUpperCase()}.`);
};
verify(args.pubkey ?? updater.pubkey);

// GitHub's generated notes, reduced to what the app lists: the changes, without authors,
// links, new contributors or the changelog link.
const releaseNotes = (markdown) => {
  const lines = [];
  for (const line of markdown.split(/\r?\n/)) {
    if (/^#+\s*New Contributors/i.test(line)) break;
    if (/^\*\*Full Changelog\*\*/.test(line)) continue;
    lines.push(line.replace(/^(\s*[*-]\s.*?) by @\S+ in https:\/\/\S+$/, "$1"));
  }
  return lines.join("\n").trim();
};
const notes = args["notes-file"]
  ? releaseNotes(NodeFS.readFileSync(args["notes-file"], "utf8"))
  : "";

const downloadBase =
  args["download-url-base"] ??
  (repository
    ? `https://github.com/${repository}/releases/download/${encodeURIComponent(tag)}`
    : fail("--repository (or GITHUB_REPOSITORY) or --download-url-base is required."));
const platform = {
  signature,
  url: `${downloadBase.replace(/\/+$/, "")}/${encodeURIComponent(installerName)}`,
};
const manifest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  // The updater looks for "<os>-<arch>-<installer>" first, then "<os>-<arch>". Installs of the
  // earlier app's MSI find no "-msi" entry and take the NSIS installer too.
  platforms: { "windows-x86_64": platform, "windows-x86_64-nsis": platform },
};
const out = args.out ?? NodePath.join(dir, "latest.json");
NodeFS.writeFileSync(out, `${JSON.stringify(manifest, null, 2)}\n`);
console.log(`Wrote ${out}: ${installerName} at ${platform.url}`);
