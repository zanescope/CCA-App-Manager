// SPDX-License-Identifier: AGPL-3.0-only
// Keep the DNS check in the socket's lookup callback. Checking an address and
// then letting fetch resolve the host again would leave a DNS rebinding gap.
import dns from "node:dns";
import http from "node:http";
import https from "node:https";
import { BlockList, isIP } from "node:net";
import { Readable } from "node:stream";

// A mismatch against an authenticated package or previously published
// object is not a transient outage. Keep it visible to automation.
export class IntegrityError extends Error {}

const globalV6 = new BlockList();
globalV6.addSubnet("2000::", 3, "ipv6");
const reserved = new BlockList();
for (const [ip, prefix] of [
  ["0.0.0.0", 8], ["10.0.0.0", 8], ["100.64.0.0", 10], ["127.0.0.0", 8],
  ["169.254.0.0", 16], ["172.16.0.0", 12], ["192.0.0.0", 24], ["192.0.2.0", 24],
  ["192.88.99.0", 24], ["192.168.0.0", 16], ["198.18.0.0", 15], ["198.51.100.0", 24],
  ["203.0.113.0", 24], ["224.0.0.0", 3],
]) reserved.addSubnet(ip, prefix);
for (const [ip, prefix] of [
  ["2001::", 23], ["2001:db8::", 32], ["2002::", 16], ["3ffe::", 16], ["3fff::", 20],
]) reserved.addSubnet(ip, prefix, "ipv6");

function publicAddress(address) {
  if (isIP(address) === 4) return !reserved.check(address);
  return isIP(address) === 6 && globalV6.check(address, "ipv6") && !reserved.check(address, "ipv6");
}

export function isTrustedMsDeliveryHost(hostname) {
  const host = String(hostname).toLowerCase();
  return host === "dl.delivery.mp.microsoft.com" || host.endsWith(".dl.delivery.mp.microsoft.com");
}

export function validateUpstreamUrl(url, { allowLocalTest = false, allowTrustedDeliveryHttp = false } = {}) {
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    throw new Error("Invalid upstream URL");
  }
  const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
  const local = allowLocalTest && ["127.0.0.1", "localhost", "::1"].includes(host);
  if (parsed.username || parsed.password || parsed.port === "0") {
    throw new Error("Refusing credentials or invalid port in upstream URL");
  }
  if (!local && (isIP(host) ? !publicAddress(host) :
    !host.includes(".") || /(^|\.)(localhost|local|internal|home\.arpa)$/.test(host))) {
    throw new Error("Refusing private or loopback upstream host");
  }
  const delivery = allowTrustedDeliveryHttp && isTrustedMsDeliveryHost(host) && !parsed.port;
  if (parsed.protocol !== "https:" && !(parsed.protocol === "http:" && (local || delivery))) {
    throw new Error("Upstream URL must use https://");
  }
  parsed.hash = "";
  return parsed;
}

export function upstreamLookup(host, options, done, lookup = dns.lookup) {
  lookup(host, { all: true, verbatim: true }, (error, addresses) => {
    if (error) return done(error);
    const local = host === "localhost" || host === "localhost.";
    if (!addresses.length || addresses.some(({ address }) => local ?
      address !== "127.0.0.1" && address !== "::1" : !publicAddress(address))) {
      return done(new Error("Refusing non-public upstream DNS answer"));
    }
    if (options.all) return done(null, addresses);
    const record = addresses.find(item => !options.family || item.family === options.family);
    if (!record) return done(new Error("Upstream address family unavailable"));
    done(null, record.address, record.family);
  });
}

function directRequest(url, { method, signal, headers, body }) {
  const client = url.startsWith("https:") ? https : http;
  return new Promise((resolve, reject) => {
    const req = client.request(url, {
      method, signal, headers, lookup: upstreamLookup, agent: false,
    }, message => {
      const responseHeaders = new Headers();
      for (const [key, value] of Object.entries(message.headers)) {
        if (value !== undefined) responseHeaders.set(key, String(value));
      }
      const body = Readable.toWeb(message, {
        strategy: { highWaterMark: 64 * 1024, size: chunk => chunk.byteLength },
      });
      resolve({ status: message.statusCode, headers: responseHeaders, body });
    });
    req.on("error", reject);
    req.end(body);
  });
}

export async function closeResponse(response) {
  await response.body?.cancel?.().catch(() => {});
}

// An absolute deadline covers redirects, DNS, headers and body consumption.
export async function openUpstream(url, {
  fetchImpl = directRequest, method = "GET", body, headers = {}, allowLocalTest,
  allowTrustedDeliveryHttp, deliveryOnly = false, headAfterRedirect = false,
  redirect = "manual", signal = AbortSignal.timeout(45_000),
} = {}) {
  const seen = new Set();
  for (let hop = 0; hop <= 6; hop++) {
    const parsed = validateUpstreamUrl(url, { allowLocalTest, allowTrustedDeliveryHttp });
    if (deliveryOnly && (!isTrustedMsDeliveryHost(parsed.hostname) || parsed.port)) {
      throw new Error("Unexpected Microsoft Store delivery redirect");
    }
    const current = parsed.href;
    if (seen.has(current)) throw new Error("Upstream redirect loop");
    seen.add(current);
    const response = await fetchImpl(current, {
      method, signal, redirect, body, headers: { "User-Agent": "cca-mirror-prober/1.0", ...headers },
    });
    if (response.status === 200) return { url: current, response };
    await closeResponse(response);
    if (redirect === "error" || ![301, 302, 303, 307, 308].includes(response.status)) {
      const error = new Error("Upstream request failed with HTTP " + response.status);
      error.status = response.status;
      throw error;
    }
    const location = response.headers.get("location");
    if (!location) throw new Error("Redirect response missing Location header");
    try {
      url = new URL(location, current);
    } catch {
      throw new Error("Invalid upstream redirect");
    }
    if (headAfterRedirect) method = "HEAD";
  }
  throw new Error("Too many upstream redirects");
}

export function checkContentLength(response, limit) {
  const length = response.headers.get("content-length");
  if (length !== null && (!/^\d+$/.test(length) || Number(length) > limit)) {
    throw new Error("Upstream response exceeded maxBytes or has an invalid length");
  }
  const encoding = response.headers.get("content-encoding");
  if (encoding && encoding.toLowerCase() !== "identity") throw new Error("Unexpected upstream content encoding");
}

export async function fetchMetadata(url, { limit = 2 * 1024 ** 2, ...options } = {}) {
  const { response, url: finalUrl } = await openUpstream(url, options);
  try {
    checkContentLength(response, limit);
    let size = 0;
    const chunks = [];
    for await (const chunk of response.body) {
      size += chunk.byteLength;
      if (size > limit) throw new Error("Metadata response exceeded " + limit + " bytes");
      chunks.push(chunk);
    }
    return { text: Buffer.concat(chunks, size).toString("utf8"), url: finalUrl };
  } finally {
    await closeResponse(response);
  }
}
