// Pure zero-dependency Sparkle appcast XML parser for official macOS desktop feeds.
// Extracts full-installer <enclosure> items while ignoring delta-only <sparkle:deltas> blocks.
//
// SPDX-License-Identifier: AGPL-3.0-only

import { compareVersions, isStableVersion } from "./client-version.mjs";
export { compareVersions };

function decodeXmlEntities(text) {
  return String(text || "")
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'");
}

function parseAttributes(attrString) {
  const attrs = {};
  const re = /([A-Za-z0-9_:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  let match;
  while ((match = re.exec(attrString)) !== null) {
    attrs[match[1]] = decodeXmlEntities(match[2] ?? match[3] ?? "");
  }
  return attrs;
}

function extractTagText(xml, tagName) {
  const escaped = tagName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const re = new RegExp(`<${escaped}(?:\\s[^>]*)?>([\\s\\S]*?)<\\/${escaped}>`, "i");
  const match = xml.match(re);
  if (!match) return null;
  const raw = match[1].replace(/^<!\[CDATA\[([\s\S]*?)\]\]>$/, "$1").trim();
  return raw ? decodeXmlEntities(raw) : null;
}


/**
 * Parse all full-package items from a Sparkle appcast XML string, sorted newest-first.
 */
export function parseSparkleAppcast(xmlText) {
  const text = String(xmlText || "").replace(/<!--[\s\S]*?-->/g, "");
  const itemRe = /<item\b[^>]*>([\s\S]*?)<\/item>/gi;
  const items = [];
  let itemMatch;

  while ((itemMatch = itemRe.exec(text)) !== null) {
    const bodyWithoutDeltas = itemMatch[1].replace(/<sparkle:deltas\b[^>]*>[\s\S]*?<\/sparkle:deltas>/gi, "");
    const channel = extractTagText(bodyWithoutDeltas, "sparkle:channel");
    if (channel && !/^stable$/i.test(channel)) continue;
    const attrs = Array.from(bodyWithoutDeltas.matchAll(/<enclosure\b([^>]*?)\/?>/gi), m => parseAttributes(m[1]))
      .find(item => !item["sparkle:deltaFrom"] && (!item["sparkle:os"] || /^(macos|osx)$/i.test(item["sparkle:os"])));
    if (!attrs) continue;
    const url = attrs.url?.trim();
    if (!url) continue;

    const shortVersion =
      attrs["sparkle:shortVersionString"] ||
      extractTagText(bodyWithoutDeltas, "sparkle:shortVersionString") ||
      "";
    const buildVersion =
      attrs["sparkle:version"] ||
      extractTagText(bodyWithoutDeltas, "sparkle:version") ||
      "";
    const version = (shortVersion || buildVersion || "").trim();
    if (!isStableVersion(version)) continue;
    const lengthRaw = /^\d+$/.test(attrs.length) ? Number(attrs.length) : null;

    items.push({
      version,
      shortVersion: shortVersion || null,
      buildVersion: buildVersion || null,
      url,
      length: Number.isSafeInteger(lengthRaw) && lengthRaw > 0 ? lengthRaw : null,
      edSignature: attrs["sparkle:edSignature"] || null,
      os: attrs["sparkle:os"] || null,
      pubDate: extractTagText(bodyWithoutDeltas, "pubDate"),
      releaseNotesUrl: extractTagText(bodyWithoutDeltas, "sparkle:releaseNotesLink"),
    });
  }

  return items.sort((a, b) => compareVersions(b.version, a.version) ||
    Number(isStableVersion(b.buildVersion)) - Number(isStableVersion(a.buildVersion)) ||
    compareVersions(b.buildVersion, a.buildVersion) || 0);
}
