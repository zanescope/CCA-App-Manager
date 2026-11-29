// A native streaming SHA-256 keeps whole-installation checks practical in Rust debug builds.
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const { createHash } = require("node:crypto");
const root = process.argv[2];
const tree = createHash("sha256");
const buffer = Buffer.allocUnsafe(128 * 1024);
let files = 0;

function record(parts) { tree.update(JSON.stringify(parts) + "\n"); }

function walk(relative) {
  const entries = fs.readdirSync(path.join(root, relative), { withFileTypes: true });
  entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  for (const entry of entries) {
    const rel = path.posix.join(relative, entry.name);
    const full = path.join(root, rel);
    if (entry.isSymbolicLink()) {
      record(["link", rel, fs.readlinkSync(full)]);
    } else if (entry.isDirectory()) {
      record(["directory", rel]); walk(rel);
    } else if (entry.isFile()) {
      const file = createHash("sha256");
      const fd = fs.openSync(full, "r");
      try {
        let count;
        while ((count = fs.readSync(fd, buffer)) > 0) file.update(buffer.subarray(0, count));
      } finally { fs.closeSync(fd); }
      record(["file", rel, file.digest("hex")]);
      files++;
    } else {
      throw Error("Unexpected filesystem entry in the editor installation");
    }
  }
}

walk("");
process.stdout.write(JSON.stringify({files, sha256: tree.digest("hex")}));
