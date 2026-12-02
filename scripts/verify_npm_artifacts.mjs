import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const stage = resolve(process.argv[2] ?? "npm-stage");
const root = fileURLToPath(new URL("../", import.meta.url));
const launcher = JSON.parse(readFileSync(join(root, "npm/launcher/package.json"), "utf8"));
const tarballs = readdirSync(stage).filter(name => name.endsWith(".tgz"));
const nativePrefix = `thatgfsj-codeidx-${process.platform}-`;
assert.ok(tarballs.some(name => name.startsWith(nativePrefix)), `missing native package for ${process.platform}`);
if (process.platform === "linux") {
  assert.ok(tarballs.some(name => name.startsWith("thatgfsj-codeidx-0.")), "missing launcher tarball");
  assert.ok(tarballs.length >= 2, "Linux summary artifact should include native and launcher tarballs");
} else {
  assert.equal(tarballs.length, 1, `expected one native tarball, got ${tarballs}`);
}
console.log(`Verified ${tarballs.length} npm tarball(s) for ${process.platform}`);
