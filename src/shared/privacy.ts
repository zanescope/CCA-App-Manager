function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function asciiLowerCode(code: number): number {
  return code >= 65 && code <= 90 ? code + 32 : code;
}

function matchesAsciiIgnoreCaseAt(text: string, idx: number, lowerNeedle: string): boolean {
  if (idx < 0 || idx + lowerNeedle.length > text.length) return false;
  for (let i = 0; i < lowerNeedle.length; i++) {
    if (asciiLowerCode(text.charCodeAt(idx + i)) !== lowerNeedle.charCodeAt(i)) {
      return false;
    }
  }
  return true;
}

/**
 * Pure ASCII case-insensitive search operating directly on original UTF-16 code-unit indices.
 * Avoids JS `.toLowerCase()` length-expanding Unicode case-folding (e.g. Turkish `İ` U+0130 ->
 * `i\u0307`, +1 UTF-16 code unit) which otherwise shifts every subsequent index and breaks masking!
 */
function indexOfAsciiIgnoreCase(text: string, lowerNeedle: string, fromIdx: number): number {
  const limit = text.length - lowerNeedle.length;
  for (let i = Math.max(0, fromIdx); i <= limit; i++) {
    if (matchesAsciiIgnoreCaseAt(text, i, lowerNeedle)) {
      return i;
    }
  }
  return -1;
}

const WRAPPER_OPENS = [
  "(",
  "[",
  "{",
  "<",
  "（",
  "【",
  "《",
  "「",
  "『",
  "〔",
  "〈",
  "“",
  "‘",
] as const;
const WRAPPER_CLOSES = [
  ")",
  "]",
  "}",
  ">",
  "）",
  "】",
  "》",
  "」",
  "』",
  "〕",
  "〉",
  "”",
  "’",
] as const;
const WRAPPER_COUNT = WRAPPER_OPENS.length;
const OUTER_AUTO_CLOSE_START = 2;
const FULLWIDTH_WRAPPER_START = 4;

function wrapperOpenIndex(ch: string): number {
  return WRAPPER_OPENS.indexOf(ch as (typeof WRAPPER_OPENS)[number]);
}

function wrapperCloseIndex(ch: string): number {
  return WRAPPER_CLOSES.indexOf(ch as (typeof WRAPPER_CLOSES)[number]);
}

function isFullwidthWrapperChar(ch: string): boolean {
  const openIdx = wrapperOpenIndex(ch);
  if (openIdx >= FULLWIDTH_WRAPPER_START) return true;
  const closeIdx = wrapperCloseIndex(ch);
  return closeIdx >= FULLWIDTH_WRAPPER_START;
}

function isCjkScriptCodePoint(cp: number): boolean {
  return (
    (cp >= 0x1100 && cp <= 0x11ff) ||
    (cp >= 0x3040 && cp <= 0x30ff) ||
    (cp >= 0x3100 && cp <= 0x312f) ||
    (cp >= 0x3130 && cp <= 0x318f) ||
    (cp >= 0x31a0 && cp <= 0x31ff) ||
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0x4e00 && cp <= 0x9fff) ||
    (cp >= 0xa960 && cp <= 0xa97f) ||
    (cp >= 0xac00 && cp <= 0xd7ff) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xff65 && cp <= 0xffdc) ||
    (cp >= 0x20000 && cp <= 0x3ffff)
  );
}

function isApostropheWordCharAt(text: string, idx: number): boolean {
  if (idx < 0 || idx >= text.length) return false;
  const cp = text.codePointAt(idx);
  if (cp === undefined || isCjkScriptCodePoint(cp)) return false;
  return /^[\p{L}\p{N}]$/u.test(String.fromCodePoint(cp));
}

function isAsciiHexDigitCode(code: number): boolean {
  return (
    (code >= 48 && code <= 57) || (code >= 65 && code <= 70) || (code >= 97 && code <= 102)
  );
}

function startsWithPercentEncodedByteAt(text: string, idx: number): boolean {
  return (
    idx >= 0 &&
    idx + 2 < text.length &&
    text.charCodeAt(idx) === 37 &&
    isAsciiHexDigitCode(text.charCodeAt(idx + 1)) &&
    isAsciiHexDigitCode(text.charCodeAt(idx + 2))
  );
}

function isInnerApostropheContinuationAt(text: string, idx: number): boolean {
  return startsWithPercentEncodedByteAt(text, idx) || isApostropheWordCharAt(text, idx);
}

function isUrlInternalContinuationChar(ch: string): boolean {
  return (
    ch === "@" ||
    ch === "&" ||
    ch === "=" ||
    ch === "/" ||
    ch === "_" ||
    ch === "~" ||
    ch === "+" ||
    ch === "$" ||
    ch === "*" ||
    ch === "-" ||
    ch === "?" ||
    ch === "#" ||
    ch === "."
  );
}

function hasLaterDelimiterInUrlToken(text: string, fromIdx: number, closeCh: string): boolean {
  for (let i = fromIdx; i < text.length; i++) {
    const ch = text[i];
    if (isQueryHardStop(ch) || httpSchemeLenAt(text, i) > 0) return false;
    if (ch === closeCh) return true;
  }
  return false;
}

function prevCodePointStart(text: string, endIdx: number): number {
  if (endIdx <= 0) return -1;
  if (endIdx >= 2) {
    const low = text.charCodeAt(endIdx - 1);
    const high = text.charCodeAt(endIdx - 2);
    if (low >= 0xdc00 && low <= 0xdfff && high >= 0xd800 && high <= 0xdbff) {
      return endIdx - 2;
    }
  }
  return endIdx - 1;
}

function computeOuterUnclosed(text: string, tokenStart: number): boolean[] {
  let segStart = 0;
  for (let i = tokenStart - 1; i >= 0; i--) {
    const ch = text[i];
    if (ch === "\n" || ch === "\r" || ch === '"') {
      segStart = i + 1;
      break;
    }
  }
  const counts = new Array<number>(WRAPPER_COUNT).fill(0);
  for (let i = segStart; i < tokenStart; i++) {
    const ch = text[i];
    const openIdx = wrapperOpenIndex(ch);
    if (openIdx >= 0) {
      counts[openIdx] += 1;
      continue;
    }
    const closeIdx = wrapperCloseIndex(ch);
    if (closeIdx >= 0 && counts[closeIdx] > 0) {
      if (ch === "’" && isInnerApostropheContinuationAt(text, i + 1)) {
        continue;
      }
      counts[closeIdx] -= 1;
    }
  }
  return counts.map((n) => n > 0);
}

/**
 * Hard URL/token stops outside `?query`/`#fragment` and sensitive credential values.
 * IDNA dot separators (`。` U+3002, `．` U+FF0E, `｡` U+FF61) are handled contextually via
 * `isIdnaDot` / `isIdnaDotSentenceStop` so UTS #46 domain labels, passwords, and tokens
 * containing `。` are redacted completely while Chinese sentence periods (`...v1。请重试`) stay intact.
 */
function isHardUrlStop(ch: string): boolean {
  return (
    /\s/.test(ch) ||
    ch === '"' ||
    ch === "\\" ||
    ch === "<" ||
    ch === ">" ||
    ch === "{" ||
    ch === "}" ||
    ch === "，" ||
    ch === "；" ||
    ch === "：" ||
    isFullwidthWrapperChar(ch)
  );
}

/**
 * Unconditional hard stops INSIDE `?query`/`#fragment`, `userinfo@host`, and sensitive token
 * values (`?token=...`, `Bearer ...`). All 9 paired wrappers (`()`, `[]`, `{}`, `<>`, `（）`,
 * `【】`, `《》`, `「」`, `『』`) are tracked by balanced inner depth + unclosed outer wrapper
 * prefix so nested tokens like `?token=abc【x{内部密钥}，】尾部密钥` redact in full while outer
 * wrappers (`（目标：https://...），已拦截`, `{url: https://...}`) stop cleanly.
 */
function isQueryHardStop(ch: string): boolean {
  return /\s/.test(ch) || ch === '"' || ch === "\\";
}

function isFullwidthValuePunct(ch: string): boolean {
  return ch === "，" || ch === "；" || ch === "：";
}

function isIdnaDot(ch: string): boolean {
  return ch === "。" || ch === "．" || ch === "｡";
}

function isUrlAsciiContinuation(ch: string): boolean {
  const code = ch.charCodeAt(0);
  if (code < 0x21 || code > 0x7e) return false;
  return ch !== '"' && ch !== "\\" && ch !== "<" && ch !== ">" && ch !== "{" && ch !== "}";
}

function isIdnaDotSentenceStop(
  text: string,
  afterIdx: number,
  allowAmpHashAsContinuation: boolean,
  inAuthority: boolean,
): boolean {
  for (let i = afterIdx; i < text.length; i++) {
    const ch = text[i];
    if (isHardUrlStop(ch)) return true;
    if (isIdnaDot(ch)) {
      if (inAuthority) {
        // Another IDNA dot followed immediately by a non-stop label char (e.g.
        // `api.service。客户专域。中国` or `api.service。客户专域。中国/v1`) indicates a
        // multi-label IDN host rather than a single Chinese sentence!
        if (i + 1 < text.length) {
          const nextCh = text[i + 1];
          if (
            !isHardUrlStop(nextCh) &&
            !isIdnaDot(nextCh) &&
            !isHostTerminator(nextCh) &&
            nextCh !== "/" &&
            nextCh !== "?" &&
            nextCh !== "#"
          ) {
            return false;
          }
        }
        continue;
      }
      return true;
    }
    if ((ch === "," || ch === ";") && httpSchemeLenAt(text, i + 1) > 0) return true;
    if (ch === "&" || ch === "#") return !allowAmpHashAsContinuation;
    if (isUrlAsciiContinuation(ch)) return false;
  }
  return true;
}

function httpSchemeLenAt(text: string, idx: number): number {
  if (matchesAsciiIgnoreCaseAt(text, idx, "https://")) return 8;
  if (matchesAsciiIgnoreCaseAt(text, idx, "http://")) return 7;
  return 0;
}

function hasAtSignInAuthorityAhead(text: string, fromIdx: number): boolean {
  for (let i = fromIdx; i < text.length; i++) {
    const ch = text[i];
    if (ch === "@") return true;
    if (ch === "/" || ch === "?" || ch === "#" || isQueryHardStop(ch)) return false;
    if ((ch === "," || ch === ";") && httpSchemeLenAt(text, i + 1) > 0) return false;
  }
  return false;
}

/**
 * True ONLY when a punctuation character is followed by a chain of closing wrappers/delimiters
 * ending at EOF, whitespace/hard stop, an outer unclosed fullwidth wrapper, a sentence-ending
 * `。` (outside query/credential values), or the next `http(s)://` URL.
 * Prevents `,'FICTITIOUS_SUFFIX`, `,)FICTITIOUS_SUFFIX`, `,'。测试密钥`, `，测试密钥`, or
 * `】测试密钥` from prematurely truncating redaction.
 */
const ZERO_OUTER: readonly boolean[] = new Array<boolean>(WRAPPER_COUNT).fill(false);
const ZERO_DEPTHS: readonly number[] = new Array<number>(WRAPPER_COUNT).fill(0);

function isTrailingBoundaryAfterPunct(
  text: string,
  afterIdx: number,
  openingSingleQuote: boolean,
  inQueryOrValue: boolean,
  outerUnclosed: readonly boolean[] = ZERO_OUTER,
  depths: readonly number[] = ZERO_DEPTHS,
): boolean {
  // While inside ANY unclosed inner wrapper (e.g. `【x{内部密钥}，】尾部密钥` or `(a,)xyz`),
  // punctuation can NEVER terminate the query/token before that inner wrapper closes!
  if (inQueryOrValue && depths.some((n) => n > 0)) {
    return false;
  }
  let i = afterIdx;
  while (i < text.length) {
    if (httpSchemeLenAt(text, i) > 0) return true;
    const ch = text[i];
    if (inQueryOrValue ? isQueryHardStop(ch) : isHardUrlStop(ch)) return true;
    if (isIdnaDot(ch)) {
      if (inQueryOrValue) {
        i += 1;
        continue;
      }
      return isIdnaDotSentenceStop(text, i + 1, false, false);
    }
    if (inQueryOrValue && isFullwidthValuePunct(ch)) {
      i += 1;
      continue;
    }
    const closeIdx = wrapperCloseIndex(ch);
    if (closeIdx >= 0 && ch === "’" && isInnerApostropheContinuationAt(text, i + 1)) {
      return false;
    }
    if (closeIdx >= OUTER_AUTO_CLOSE_START) {
      if (inQueryOrValue && outerUnclosed[closeIdx]) {
        return true;
      }
      i += 1;
      continue;
    }
    if (ch === "'") {
      if (!openingSingleQuote) return false;
      i += 1;
      continue;
    }
    if (ch === ")" || ch === "]" || ch === "," || ch === ";") {
      i += 1;
      continue;
    }
    return false;
  }
  return true;
}

function isHostTerminator(ch: string): boolean {
  return ch === "," || ch === ";" || ch === "(" || ch === ")" || ch === "]" || ch === "'";
}

function findSensitiveValueEnd(
  text: string,
  start: number,
  stopAtAmpOrHash: boolean,
  openingSingleQuote: boolean,
  outerUnclosed: readonly boolean[],
): number {
  const depths = new Array<number>(WRAPPER_COUNT).fill(0);
  for (let i = start; i < text.length; i++) {
    const ch = text[i];
    if (isQueryHardStop(ch)) return i;
    if (stopAtAmpOrHash && (ch === "&" || ch === "#")) return i;
    if (isIdnaDot(ch) || isFullwidthValuePunct(ch)) {
      // Fail closed inside sensitive query/Bearer values: `。`/`．`/`｡` and fullwidth
      // `，`/`；`/`：` ONLY end the value when outside all inner wrappers AND strictly
      // trailing before EOF, whitespace, closing outer wrappers, or the next URL.
      if (
        isTrailingBoundaryAfterPunct(text, i + 1, openingSingleQuote, true, outerUnclosed, depths)
      ) {
        return i;
      }
      continue;
    }
    const openIdx = wrapperOpenIndex(ch);
    if (openIdx >= 0) {
      depths[openIdx] += 1;
      continue;
    }
    const closeIdx = wrapperCloseIndex(ch);
    if (closeIdx >= 0) {
      if (ch === "’" && isInnerApostropheContinuationAt(text, i + 1)) {
        continue;
      }
      if (depths[closeIdx] > 0) {
        depths[closeIdx] -= 1;
        continue;
      }
      if (
        (closeIdx >= OUTER_AUTO_CLOSE_START && outerUnclosed[closeIdx]) ||
        isTrailingBoundaryAfterPunct(text, i + 1, openingSingleQuote, true, outerUnclosed, depths)
      ) {
        return i;
      }
      continue;
    }
    if (ch === "'") {
      if (
        openingSingleQuote &&
        isTrailingBoundaryAfterPunct(text, i + 1, openingSingleQuote, true, outerUnclosed, depths)
      ) {
        return i;
      }
    } else if (ch === "," || ch === ";") {
      if (
        isTrailingBoundaryAfterPunct(text, i + 1, openingSingleQuote, true, outerUnclosed, depths)
      ) {
        return i;
      }
    }
  }
  return text.length;
}

function tryMaskDelimitedUrl(
  text: string,
  schemeStart: number,
): { end: number; masked: string } | null {
  if (schemeStart >= 2 && text[schemeStart - 1] === '"' && text[schemeStart - 2] === "\\") {
    let bsCount = 0;
    let p = schemeStart - 2;
    while (p >= 0 && text[p] === "\\") {
      bsCount += 1;
      p -= 1;
    }
    if (bsCount % 2 === 1) {
      for (let i = schemeStart; i < text.length; i++) {
        const ch = text[i];
        if (/\s/.test(ch)) break;
        if (ch === "\\") {
          if (i + 1 < text.length && text[i + 1] === '"') {
            const masked = tryMaskStandaloneUrl(text.slice(schemeStart, i));
            if (masked !== null) return { end: i, masked };
          }
          break;
        }
      }
      return null;
    }
  }
  if (schemeStart === 0) return null;
  const openCh = text[schemeStart - 1];
  if (openCh === '"' || openCh === "`") {
    for (let i = schemeStart; i < text.length; i++) {
      const ch = text[i];
      if (/\s/.test(ch) || ch === "\\") break;
      if (ch === openCh) {
        const masked = tryMaskStandaloneUrl(text.slice(schemeStart, i));
        if (masked !== null) return { end: i, masked };
        break;
      }
    }
    return null;
  }
  if (openCh === "'") {
    const beforeQuoteIdx = prevCodePointStart(text, schemeStart - 1);
    if (beforeQuoteIdx >= 0 && isApostropheWordCharAt(text, beforeQuoteIdx)) {
      return null;
    }
    for (let i = schemeStart; i < text.length; i++) {
      const ch = text[i];
      if (/\s/.test(ch) || ch === "\\") break;
      if (ch === "'") {
        // Treat `'` followed by a non-CJK letter/digit (`d'été`, `p'w`), percent-encoded byte
        // (`d'%C3%A9t%C3%A9` from `encodeURIComponent`), or a URL-internal char preceding a later
        // closing `'` in the same URL token as an inner apostrophe, while CJK prose closes cleanly.
        const isInner =
          isInnerApostropheContinuationAt(text, i + 1) ||
          (i + 1 < text.length &&
            isUrlInternalContinuationChar(text[i + 1]) &&
            hasLaterDelimiterInUrlToken(text, i + 1, "'"));
        if (!isInner) {
          const masked = tryMaskStandaloneUrl(text.slice(schemeStart, i));
          if (masked !== null) return { end: i, masked };
        }
      }
    }
    return null;
  }
  const openIdx = wrapperOpenIndex(openCh);
  if (openIdx >= 0) {
    const openC = WRAPPER_OPENS[openIdx];
    const closeC = WRAPPER_CLOSES[openIdx];
    let depth = 0;
    for (let i = schemeStart; i < text.length; i++) {
      const ch = text[i];
      if (isQueryHardStop(ch)) break;
      if (ch === openC) {
        depth += 1;
      } else if (ch === closeC) {
        if (closeC === "’") {
          const isInner =
            isInnerApostropheContinuationAt(text, i + 1) ||
            (i + 1 < text.length &&
              isUrlInternalContinuationChar(text[i + 1]) &&
              hasLaterDelimiterInUrlToken(text, i + 1, "’"));
          if (isInner) {
            continue;
          }
        }
        if (depth > 0) {
          depth -= 1;
        } else {
          const masked = tryMaskStandaloneUrl(text.slice(schemeStart, i));
          if (masked !== null) return { end: i, masked };
          if (closeC !== "’") return null;
        }
      }
    }
  }
  return null;
}

/**
 * Character-level RFC 3986 + UTS #46 IDNA URL redactor aligned with Rust `workbench::redaction::mask_sensitive`:
 * - Handles full RFC 3986 sub-delims in `userinfo` (`user:p'w@host`, `user:p,w@host`),
 *   IDNA dot separators (`。`, `．`, `｡`) in domains/passwords/queries, paired fullwidth
 *   wrappers (`【...】`, `（...）`, `《...》`, `「...」`, `『...』`), and `?query`/`#fragment`
 *   (`?token=abc,'FICTITIOUS_SUFFIX`, `?token=abc【测试密钥】`) without leaking suffixes.
 * - Stops before `\` so JSON-escaped `\"` is NEVER corrupted if invoked on serialized JSON.
 * - Handles comma/semicolon-separated URL lists and proxy-path nested URLs cleanly.
 */
function maskHttpUrls(input: string): string {
  let out = "";
  let cursor = 0;
  while (cursor < input.length) {
    let found = -1;
    let schemeLen = 0;
    for (let i = cursor; i < input.length; i++) {
      const c = input[i];
      if (c === "h" || c === "H") {
        const len = httpSchemeLenAt(input, i);
        if (len > 0) {
          found = i;
          schemeLen = len;
          break;
        }
      }
    }
    if (found < 0) {
      out += input.slice(cursor);
      break;
    }

    out += input.slice(cursor, found);
    const delimited = tryMaskDelimitedUrl(input, found);
    if (delimited !== null) {
      out += delimited.masked;
      cursor = delimited.end;
      continue;
    }
    const openingSq = found > 0 && input[found - 1] === "'";
    const outerUnclosed = computeOuterUnclosed(input, found);
    const authStart = found + schemeLen;

    // Step 1: Bound authority candidate before `/`, `?`, `#`, hard stops, sentence-ending `。`
    // (preserving bare & mixed IDN domains like `https://api。客户专域。中国` and
    // `https://api.service。客户专域。中国/v1` and `userinfo@host` while keeping Chinese prose
    // stops after ASCII FQDNs like `https://api.example.com。请重试`), or `,http(s)://`.
    let authLimit = input.length;
    let sawAsciiDot = false;
    let sawIdnaDot = false;
    for (let i = authStart; i < input.length; i++) {
      const ch = input[i];
      if (ch === "/" || ch === "?" || ch === "#" || isQueryHardStop(ch)) {
        authLimit = i;
        break;
      }
      if (
        isFullwidthValuePunct(ch) ||
        isFullwidthWrapperChar(ch) ||
        ch === "{" ||
        ch === "}" ||
        ch === "<" ||
        ch === ">"
      ) {
        if (!hasAtSignInAuthorityAhead(input, i + 1)) {
          authLimit = i;
          break;
        }
        continue;
      }
      if (ch === ".") {
        sawAsciiDot = true;
        continue;
      }
      if (isIdnaDot(ch)) {
        if (hasAtSignInAuthorityAhead(input, i + 1)) {
          continue;
        }
        if (isTrailingBoundaryAfterPunct(input, i + 1, openingSq, false, outerUnclosed)) {
          authLimit = i;
          break;
        }
        if (!sawAsciiDot || sawIdnaDot || !isIdnaDotSentenceStop(input, i + 1, true, true)) {
          sawIdnaDot = true;
          continue;
        }
        authLimit = i;
        break;
      }
      if ((ch === "," || ch === ";") && httpSchemeLenAt(input, i + 1) > 0) {
        authLimit = i;
        break;
      }
    }
    const cand = input.slice(authStart, authLimit);
    const atPos = cand.lastIndexOf("@");
    let authEnd = authLimit;
    if (atPos >= 0) {
      const afterAt = cand.slice(atPos + 1);
      const ipv6Skip = afterAt.startsWith("[") ? Math.max(0, afterAt.indexOf("]") + 1) : 0;
      for (let j = ipv6Skip; j < afterAt.length; j++) {
        if (isHostTerminator(afterAt[j])) {
          authEnd = authStart + atPos + 1 + j;
          break;
        }
      }
    } else {
      const ipv6Skip = cand.startsWith("[") ? Math.max(0, cand.indexOf("]") + 1) : 0;
      for (let j = ipv6Skip; j < cand.length; j++) {
        if (isHostTerminator(cand[j])) {
          authEnd = authStart + j;
          break;
        }
      }
    }

    // Step 2: Scan path + query/fragment until true URL end (stopping before nested proxy `http(s)://` in path).
    let end = authEnd;
    if (end < input.length && (input[end] === "/" || input[end] === "?" || input[end] === "#")) {
      let sawQf = false;
      const depths = new Array<number>(WRAPPER_COUNT).fill(0);
      end = input.length;
      for (let i = authEnd; i < input.length; i++) {
        const ch = input[i];
        if (!sawQf && httpSchemeLenAt(input, i) > 0) {
          end = i;
          break;
        }
        if (sawQf ? isQueryHardStop(ch) : isHardUrlStop(ch)) {
          end = i;
          break;
        }
        if (isIdnaDot(ch)) {
          const isStop = sawQf
            ? isTrailingBoundaryAfterPunct(input, i + 1, openingSq, true, outerUnclosed, depths)
            : isIdnaDotSentenceStop(input, i + 1, false, false);
          if (isStop) {
            end = i;
            break;
          }
          continue;
        }
        if (sawQf && isFullwidthValuePunct(ch)) {
          if (
            isTrailingBoundaryAfterPunct(input, i + 1, openingSq, true, outerUnclosed, depths)
          ) {
            end = i;
            break;
          }
          continue;
        }
        if (!sawQf && (ch === "?" || ch === "#")) {
          sawQf = true;
          continue;
        }
        const openIdx = wrapperOpenIndex(ch);
        if (openIdx >= 0) {
          depths[openIdx] += 1;
          continue;
        }
        const closeIdx = wrapperCloseIndex(ch);
        if (closeIdx >= 0) {
          if (ch === "’" && isInnerApostropheContinuationAt(input, i + 1)) {
            continue;
          }
          if (depths[closeIdx] > 0) {
            depths[closeIdx] -= 1;
            continue;
          }
          if (
            (sawQf && closeIdx >= OUTER_AUTO_CLOSE_START && outerUnclosed[closeIdx]) ||
            isTrailingBoundaryAfterPunct(input, i + 1, openingSq, sawQf, outerUnclosed, depths)
          ) {
            end = i;
            break;
          }
          continue;
        }
        if (ch === "'") {
          if (
            openingSq &&
            isTrailingBoundaryAfterPunct(input, i + 1, openingSq, sawQf, outerUnclosed, depths)
          ) {
            end = i;
            break;
          }
        } else if (ch === "," || ch === ";") {
          if (
            isTrailingBoundaryAfterPunct(input, i + 1, openingSq, sawQf, outerUnclosed, depths)
          ) {
            end = i;
            break;
          }
        }
      }
    }

    out += "https://***";
    cursor = end;
  }
  return out;
}

const SENSITIVE_PARAMS = [
  "access_token=",
  "api_key=",
  "apikey=",
  "password=",
  "signature=",
  "secret=",
  "token=",
  "auth=",
  "key=",
  "sig=",
];

function maskStandaloneQueryAndBearer(input: string): string {
  // 1. Mask `Bearer <token>` using pure ASCII index search (immune to Unicode case-fold expansion).
  let out = input;
  let searchFrom = 0;
  while (searchFrom < out.length) {
    const abs = indexOfAsciiIgnoreCase(out, "bearer ", searchFrom);
    if (abs < 0) break;
    let valStart = abs + "bearer ".length;
    while (valStart < out.length && (out[valStart] === " " || out[valStart] === "\t")) {
      valStart += 1;
    }
    const openingSq = abs > 0 && out[abs - 1] === "'";
    const outerUnclosed = computeOuterUnclosed(out, abs);
    const valEnd = findSensitiveValueEnd(out, valStart, false, openingSq, outerUnclosed);
    if (valEnd > valStart) {
      out = out.slice(0, valStart) + "***" + out.slice(valEnd);
      searchFrom = valStart + 3;
    } else {
      searchFrom = valStart;
    }
  }

  // 2. Mask standalone `?token=...` / `&api_key=...` / `#sig=...` values on original UTF-16 indices.
  for (const param of SENSITIVE_PARAMS) {
    let pos = 0;
    while (pos < out.length) {
      const abs = indexOfAsciiIgnoreCase(out, param, pos);
      if (abs < 0) break;
      const valStart = abs + param.length;
      const prevCh = abs > 0 ? out[abs - 1] : "";
      if (prevCh === "?" || prevCh === "&" || prevCh === "#") {
        const openingSq = abs >= 2 && out[abs - 2] === "'";
        const outerUnclosed = computeOuterUnclosed(out, abs - 1);
        const valEnd = findSensitiveValueEnd(out, valStart, true, openingSq, outerUnclosed);
        if (valEnd > valStart) {
          out = out.slice(0, valStart) + "***" + out.slice(valEnd);
          pos = valStart + 3;
          continue;
        }
      }
      pos = valStart;
    }
  }

  return out;
}

function tryMaskStandaloneUrl(text: string): string | null {
  const trimmed = text.trim();
  const schemeLen = httpSchemeLenAt(trimmed, 0);
  if (schemeLen > 0 && !/\s/.test(trimmed)) {
    let hasExtraScheme = false;
    for (let i = schemeLen; i < trimmed.length; i++) {
      if (httpSchemeLenAt(trimmed, i) > 0) {
        hasExtraScheme = true;
        break;
      }
    }
    if (!hasExtraScheme) {
      try {
        const parsed = new URL(trimmed);
        if (parsed.protocol === "http:" || parsed.protocol === "https:") {
          const leadLen = text.length - text.trimStart().length;
          const leading = text.slice(0, leadLen);
          const trailing = text.slice(leadLen + trimmed.length);
          return `${leading}https://***${trailing}`;
        }
      } catch {
        // Fall through to prose redactor on malformed URLs.
      }
    }
  }
  return null;
}

/**
 * Mask OS home-directory username components in dedicated local path fields (`targetPath`,
 * `backupPath`, `files[*].targetPath`) by filesystem separator (`/` or `\` or EOF), so legal
 * usernames containing commas (`/Users/Doe, Jane/work`), spaces, or curly/straight apostrophes
 * (`C:\Users\O’Connor\AppData`) are always redacted completely.
 */
function maskDedicatedLocalPath(text: string): string | null {
  if (/[\r\n]/.test(text) || /https?:\/\//i.test(text)) {
    return null;
  }
  const trimmed = text.trim();
  const looksLikeLocalPath =
    trimmed.startsWith("/") ||
    trimmed.startsWith("\\") ||
    /^[A-Za-z]:[\\/]/.test(trimmed);
  if (!looksLikeLocalPath) {
    return null;
  }
  let changed = false;
  const masked = text
    .replace(/([A-Za-z]:\\{1,2}Users\\{1,2}|\\{1,2}Users\\{1,2})([^\\]+)(?=\\|$)/gi, (_m, p1) => {
      changed = true;
      return `${p1}***`;
    })
    .replace(/(\\{0,1}\/(?:Users|home)\\{0,1}\/)([^/\\]+)(?=(?:\\)?\/|$)/gi, (_m, p1) => {
      changed = true;
      return `${p1}***`;
    });
  return changed ? masked : null;
}

/**
 * Redact a dedicated URL/path field (`targetPath`, `backupPath`, `finalUrl`, `redirectLocation`).
 * Delegates to `tryMaskStandaloneUrl` (WHATWG `URL` whole-component masking), then applies
 * component-level OS local path masking before falling back to `maskSensitive`.
 */
export function maskUrlOrPathField(
  text: string | null,
  privacyMode: boolean,
  secrets: string[] = [],
): string {
  if (!text) return "未检测到";
  if (!privacyMode) return text;
  const standaloneUrl = tryMaskStandaloneUrl(text);
  if (standaloneUrl !== null) {
    return standaloneUrl;
  }
  const dedicatedPath = maskDedicatedLocalPath(text);
  if (dedicatedPath !== null) {
    return maskSensitive(dedicatedPath, true, secrets);
  }
  return maskSensitive(text, true, secrets);
}

const STANDALONE_URL_OR_PATH_KEYS = new Set([
  "targetPath",
  "target_path",
  "backupPath",
  "backup_path",
  "finalUrl",
  "final_url",
  "redirectLocation",
  "redirect_location",
]);

export function maskSensitive(
  text: string | null,
  privacyMode: boolean,
  secrets: string[] = [],
): string {
  if (!text) return "未检测到";
  if (!privacyMode) return text;

  const standaloneUrl = tryMaskStandaloneUrl(text);
  if (standaloneUrl !== null) {
    return standaloneUrl;
  }

  let masked = text;
  for (const rawSecret of secrets) {
    const secret = rawSecret.trim();
    if (secret.length >= 3) {
      masked = masked.replace(new RegExp(escapeRegExp(secret), "g"), "***");
    }
  }

  masked = masked
    .replace(
      /([A-Za-z]:\\{1,2}Users\\{1,2})(?:[^\\/:"*?<>|\r\n\t;,，；。：（）【】《》「」『』〔〕〈〉“”‘’]|(?:’)(?=(?![\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}])[\p{L}\p{N}])|,(?!\s*(?:[A-Za-z]:\\|\\|\/|https?:\/\/))(?=\s*[^\\/:"*?<>|\r\n\t;，；。：（）【】《》「」『』〔〕〈〉“”‘’]+\\))+(?=\\)/giu,
      "$1***",
    )
    .replace(
      /(\\{0,1}\/(?:Users|home)\\{0,1}\/)(?:[^/\\:"*?<>|\r\n\t;,，；。：（）【】《》「」『』〔〕〈〉“”‘’]|(?:’)(?=(?![\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}])[\p{L}\p{N}])|,(?!\s*(?:[A-Za-z]:\\|\\|\/|https?:\/\/))(?=\s*[^/\\:"*?<>|\r\n\t;，；。：（）【】《》「」『』〔〕〈〉“”‘’]+(?:\\)?\/))+(?=(?:\\)?\/)/giu,
      "$1***",
    )
    .replace(/("[A-Za-z]:\\{1,2}Users\\{1,2})[^\\/:"*?<>|\r\n\t]+(?=")/gi, "$1***")
    .replace(/("\\{0,1}\/(?:Users|home)\\{0,1}\/)[^/\\:"*?<>|\r\n\t]+(?=")/gi, "$1***")
    .replace(
      /('[A-Za-z]:\\{1,2}Users\\{1,2})(?:[^\\/:"*?<>|\r\n\t'’]|['’](?=(?![\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}])[\p{L}\p{N}]))+(?=')/giu,
      "$1***",
    )
    .replace(
      /('\\{0,1}\/(?:Users|home)\\{0,1}\/)(?:[^/\\:"*?<>|\r\n\t'’]|['’](?=(?![\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}])[\p{L}\p{N}]))+(?=')/giu,
      "$1***",
    )
    .replace(
      /([A-Za-z]:\\{1,2}Users\\{1,2})(?:[^\\/:"*?<>|\r\n\t;,，；。：（）【】《》「」『』〔〕〈〉“”‘’']|['’](?=(?![\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}])[\p{L}\p{N}]))+?(?=(?:[,;，；。：]|:(?![\\/])|\s+https?:\/\/|\t|\r?\n|$))/giu,
      "$1***",
    )
    .replace(
      /(\\{0,1}\/(?:Users|home)\\{0,1}\/)(?:[^/\\:"*?<>|\r\n\t;,，；。：（）【】《》「」『』〔〕〈〉“”‘’']|['’](?=(?![\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}])[\p{L}\p{N}]))+?(?=(?:[,;，；。：]|:(?![\\/])|\s+https?:\/\/|\t|\r?\n|$))/giu,
      "$1***",
    )
    .replace(
      /([A-Za-z]:\\{1,2}Users\\{1,2})(?:[^\\/\s:"*?<>|，,;；：)）\]}】》」』〕〉”’'\r\n]|['’](?=(?![\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}])[\p{L}\p{N}]))+/giu,
      "$1***",
    )
    .replace(
      /(\\{0,1}\/(?:Users|home)\\{0,1}\/)(?:[^/\\\s:"*?<>|，,;；：)）\]}】》」』〕〉”’'\r\n]|['’](?=(?![\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}])[\p{L}\p{N}]))+/giu,
      "$1***",
    );

  masked = maskHttpUrls(masked);
  masked = maskStandaloneQueryAndBearer(masked);
  return masked.replace(/\b(?:sk-[A-Za-z0-9_-]{6,}|AIza[0-9A-Za-z_-]{8,})\b/g, "***");
}

function maskJsonLeafStrings(value: unknown, secrets: string[], parentKey?: string): unknown {
  if (typeof value === "string") {
    if (value.length === 0) return "";
    if (parentKey && STANDALONE_URL_OR_PATH_KEYS.has(parentKey)) {
      return maskUrlOrPathField(value, true, secrets);
    }
    return maskSensitive(value, true, secrets);
  }
  if (Array.isArray(value)) {
    return value.map((item) => maskJsonLeafStrings(item, secrets));
  }
  if (value && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value)) {
      out[k] = maskJsonLeafStrings(v, secrets, k);
    }
    return out;
  }
  return value;
}

/**
 * Structurally mask every string leaf inside a JSON payload and re-serialize cleanly so
 * exported/copied privacy JSON is GUARANTEED to remain valid `JSON.parse()`-able JSON even
 * when notes contain quoted URLs (`GET "https://service.example/v1" failed`) or escapes.
 */
export function maskSensitiveJson(
  jsonText: string,
  privacyMode: boolean,
  secrets: string[] = [],
): string {
  if (!privacyMode) return jsonText;
  try {
    const parsed: unknown = JSON.parse(jsonText);
    return JSON.stringify(maskJsonLeafStrings(parsed, secrets), null, 2);
  } catch {
    return maskSensitive(jsonText, true, secrets);
  }
}

function safeDecodeURIComponent(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value.replace(/%([0-9A-Fa-f]{2})/g, (_, hex: string) =>
      String.fromCharCode(parseInt(hex, 16)),
    );
  }
}

function encodeRfc3986Secret(secret: string): string {
  return encodeURIComponent(secret).replace(
    /[!'()*]/g,
    (ch) => `%${ch.charCodeAt(0).toString(16).toUpperCase()}`,
  );
}

function segmentMatchesRequestSecret(rawSeg: string, secret: string, decSecret: string): boolean {
  const dec1 = safeDecodeURIComponent(rawSeg);
  const dec2 = safeDecodeURIComponent(dec1);
  const dec1Plus = dec1.replace(/\+/g, " ");
  const dec2Plus = dec2.replace(/\+/g, " ");
  const candidates = [rawSeg, dec1, dec2, dec1Plus, dec2Plus];
  if (secret.length < 3) {
    return candidates.some((c) => c === secret || (decSecret.length > 0 && c === decSecret));
  }
  return candidates.some(
    (c) => c.includes(secret) || (decSecret.length >= 3 && c.includes(decSecret)),
  );
}

function scrubSecretFromUrl(rawUrl: string, secret: string): string {
  if (!rawUrl || !secret) return rawUrl;
  let parsed: URL;
  try {
    parsed = new URL(rawUrl.trim());
  } catch {
    return rawUrl;
  }
  const decSecret = safeDecodeURIComponent(secret);
  const rawSegments = parsed.pathname.split("/").slice(1);
  if (rawSegments.length > 0) {
    const masked = rawSegments.map((seg) => segmentMatchesRequestSecret(seg, secret, decSecret));
    if (secret.includes("/") || decSecret.includes("/")) {
      const spanMatches = (s: number, e: number) =>
        segmentMatchesRequestSecret(rawSegments.slice(s, e + 1).join("/"), secret, decSecret);
      for (let start = 0; start < rawSegments.length; start += 1) {
        for (let end = start + 1; end < rawSegments.length; end += 1) {
          if (
            spanMatches(start, end) &&
            !spanMatches(start + 1, end) &&
            !spanMatches(start, end - 1)
          ) {
            for (let k = start; k <= end; k += 1) {
              masked[k] = true;
            }
          }
        }
      }
    }
    if (masked.some(Boolean)) {
      parsed.pathname = "/" + rawSegments.map((seg, i) => (masked[i] ? "***" : seg)).join("/");
    }
  }
  if (parsed.username || parsed.password) {
    parsed.username = "";
    parsed.password = "";
  }
  if (parsed.search && segmentMatchesRequestSecret(parsed.search, secret, decSecret)) {
    parsed.search = "";
  }
  if (parsed.hash && segmentMatchesRequestSecret(parsed.hash, secret, decSecret)) {
    parsed.hash = "";
  }
  return parsed.toString();
}

function scrubKnownSecretText(value: string, secret: string): string {
  if (!value || !secret) return value;
  let out = value.replace(/https?:\/\/[^\s"'<>()（）【】]+/gi, (match) =>
    scrubSecretFromUrl(match, secret),
  );
  if (secret.length < 3) {
    return out;
  }
  const variants = new Set<string>([secret]);
  const rfc = encodeRfc3986Secret(secret);
  variants.add(rfc);
  variants.add(rfc.toLowerCase());
  try {
    const u = new URL("https://example.invalid/x");
    u.pathname = `/${encodeURIComponent(secret)}`;
    const seg = u.pathname.slice(1);
    if (seg.length >= 3) variants.add(seg);
  } catch {
    // ignore
  }
  try {
    const form = new URLSearchParams({ k: secret }).toString().slice(2);
    if (form.length >= 3) variants.add(form);
  } catch {
    // ignore
  }
  for (const variant of variants) {
    if (variant.length >= 3 && out.includes(variant)) {
      out = out.replace(new RegExp(escapeRegExp(variant), "g"), "***");
    }
  }
  return out;
}

/**
 * Scrub any echoed occurrence of the exact API key used for a verification request immediately
 * upon receiving the response (including raw, percent-encoded, WHATWG path-encoded, and 1–2 byte
 * exact URL path segments), so clearing or changing the API key input field later can NEVER
 * re-expose a secret in either normal or privacy display modes!
 */
function sanitizeMimeEssence(raw: string): string {
  const essence = raw.split(";")[0]?.trim().toLowerCase() ?? "";
  return essence;
}

export function scrubReportEchoedSecret<
  T extends {
    message: string;
    finalUrl: string;
    endpointChecked?: string;
    requestedUrl?: string;
    redirectLocation?: string | null;
    contentType?: string | null;
    sampleModels: string[];
  },
>(report: T, requestSecret: string): T {
  const secret = requestSecret.trim();
  const baseContentType =
    typeof report.contentType === "string"
      ? sanitizeMimeEssence(report.contentType)
      : report.contentType;
  if (!secret) {
    return typeof report.contentType === "string"
      ? { ...report, contentType: baseContentType }
      : report;
  }
  const scrubUrlField = (value: string) =>
    scrubKnownSecretText(scrubSecretFromUrl(value, secret), secret);
  const scrubTextField = (value: string) => scrubKnownSecretText(value, secret);
  return {
    ...report,
    ...(typeof report.endpointChecked === "string"
      ? { endpointChecked: scrubUrlField(report.endpointChecked) }
      : {}),
    ...(typeof report.requestedUrl === "string"
      ? { requestedUrl: scrubUrlField(report.requestedUrl) }
      : {}),
    ...(typeof baseContentType === "string"
      ? { contentType: scrubTextField(baseContentType) }
      : {}),
    message: scrubTextField(report.message),
    finalUrl: scrubUrlField(report.finalUrl),
    redirectLocation: report.redirectLocation
      ? scrubUrlField(report.redirectLocation)
      : report.redirectLocation,
    sampleModels: report.sampleModels.map(scrubTextField),
  };
}

export function formatVerifyReportForDisplay<
  T extends {
    message: string;
    finalUrl: string;
    redirectLocation?: string | null;
    contentType?: string | null;
    sampleModels: string[];
  },
>(report: T, privacyMode: boolean, secrets: string[] = []): T {
  if (!privacyMode) {
    return report;
  }
  return {
    ...report,
    ...(typeof report.contentType === "string"
      ? { contentType: maskSensitive(sanitizeMimeEssence(report.contentType), true, secrets) }
      : {}),
    message: maskSensitive(report.message, true, secrets),
    finalUrl: maskUrlOrPathField(report.finalUrl, true, secrets),
    redirectLocation: report.redirectLocation
      ? maskUrlOrPathField(report.redirectLocation, true, secrets)
      : report.redirectLocation,
    sampleModels: report.sampleModels.map((model) => maskSensitive(model, true, secrets)),
  };
}
