// Pure zero-dependency Sparkle appcast XML parser for official macOS desktop feeds.
// Extracts full-installer <enclosure> items while ignoring delta-only <sparkle:deltas> blocks.
//
// SPDX-License-Identifier: AGPL-3.0-only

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

export function compareVersions(a, b) {
  const partsA = String(a || "")
    .split(/[^0-9]+/)
    .filter(Boolean)
    .map((n) => Number.parseInt(n, 10));
  const partsB = String(b || "")
    .split(/[^0-9]+/)
    .filter(Boolean)
    .map((n) => Number.parseInt(n, 10));
  const len = Math.max(partsA.length, partsB.length);
  for (let i = 0; i < len; i += 1) {
    const na = partsA[i] ?? 0;
    const nb = partsB[i] ?? 0;
    if (na !== nb) return na - nb;
  }
  return String(a || "").localeCompare(String(b || ""));
}

/**
 * Parse all full-package items from a Sparkle appcast XML string, sorted newest-first.
 */
export function parseSparkleAppcast(xmlText) {
  const text = String(xmlText || "");
  const itemRe = /<item\b[^>]*>([\s\S]*?)<\/item>/gi;
  const items = [];
  let itemMatch;

  while ((itemMatch = itemRe.exec(text)) !== null) {
    const bodyWithoutDeltas = itemMatch[1].replace(/<sparkle:deltas\b[^>]*>[\s\S]*?<\/sparkle:deltas>/gi, "");
    const enclosureMatch = bodyWithoutDeltas.match(/<enclosure\b([^>]*?)\/?>/i);
    if (!enclosureMatch) continue;
    const attrs = parseAttributes(enclosureMatch[1]);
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
    const lengthRaw = attrs.length ? Number.parseInt(attrs.length, 10) : null;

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

  return items.sort((a, b) => compareVersions(b.version, a.version));
}
