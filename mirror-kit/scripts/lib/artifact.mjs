// SPDX-License-Identifier: AGPL-3.0-only
import { createHash } from "node:crypto";
import fs from "node:fs";

// Count and hash the same stream, even for packages too large for a Node buffer.
export async function measureArtifact(filePath) {
  const stat = await fs.promises.lstat(filePath);
  if (!stat.isFile()) throw new Error(`Refusing symlink or non-file artifact: ${filePath}`);
  const digest = createHash("sha256");
  let sizeBytes = 0;
  for await (const chunk of fs.createReadStream(filePath)) {
    sizeBytes += chunk.length;
    digest.update(chunk);
  }
  if (sizeBytes !== stat.size) throw new Error(`Artifact size changed while hashing: ${filePath}`);
  return { sizeBytes, sha256: digest.digest("hex") };
}
