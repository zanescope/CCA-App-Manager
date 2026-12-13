// Microsoft Store DisplayCatalog + FE3 Delivery protocol resolver (zero external dependencies).
// Resolves the official, Microsoft-signed `.msix` / `.msixbundle` package URL, exact package
// version, byte length, and cryptographic digest directly from Microsoft's Store endpoints.
//
// SPDX-License-Identifier: AGPL-3.0-only

const DISPLAY_CATALOG_BASE = "https://displaycatalog.mp.microsoft.com/v7.0/products";
const FE3_ENDPOINT = "https://fe3.delivery.mp.microsoft.com/ClientWebService/client.asmx";
const FE3_SECURED_ENDPOINT = "https://fe3.delivery.mp.microsoft.com/ClientWebService/client.asmx/secured";
const MAX_XML_BYTES = 4 * 1024 * 1024;

function decodeXmlEntities(text) {
  return String(text || "")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&amp;/g, "&");
}

function escapeXml(text) {
  return String(text || "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");
}

export function isTrustedMsDeliveryHost(hostname) {
  const lower = String(hostname || "").toLowerCase();
  return lower === "dl.delivery.mp.microsoft.com" || lower.endsWith(".dl.delivery.mp.microsoft.com");
}

export function parsePackageFullNameVersion(packageFullName) {
  // Format: <Name>_<Version>_<Arch>_<ResourceId>_<PublisherId>
  const parts = String(packageFullName || "").trim().split("_");
  if (parts.length < 3) return null;
  const ver = parts[1]?.trim();
  return ver && /^\d+(?:\.\d+)+$/.test(ver) ? ver : null;
}

function buildSecurityHeader(created, expires) {
  return `<o:Security s:mustUnderstand="1" xmlns:o="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd">
    <Timestamp xmlns="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd">
      <Created>${escapeXml(created)}</Created>
      <Expires>${escapeXml(expires)}</Expires>
    </Timestamp>
    <wuws:WindowsUpdateTicketsToken wsu:id="ClientMSA" xmlns:wsu="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd" xmlns:wuws="http://schemas.microsoft.com/msus/2014/10/WindowsUpdateAuthorization">
      <TicketType Name="MSA" Version="1.0" Policy="MBI_SSL"><user/></TicketType>
    </wuws:WindowsUpdateTicketsToken>
  </o:Security>`;
}

function buildSoapEnvelope({ action, to, messageId, created, expires, body }) {
  return `<?xml version="1.0" encoding="utf-8"?>
<s:Envelope xmlns:a="http://www.w3.org/2005/08/addressing" xmlns:s="http://www.w3.org/2003/05/soap-envelope">
  <s:Header>
    <a:Action s:mustUnderstand="1">${escapeXml(action)}</a:Action>
    <a:MessageID>urn:uuid:${escapeXml(messageId)}</a:MessageID>
    <a:To s:mustUnderstand="1">${escapeXml(to)}</a:To>
    ${buildSecurityHeader(created, expires)}
  </s:Header>
  <s:Body>${body}</s:Body>
</s:Envelope>`;
}

async function postSoap(url, action, messageId, body, { created, expires, fetchImpl }) {
  const envelope = buildSoapEnvelope({ action, to: url, messageId, created, expires, body });
  const resp = await fetchImpl(url, {
    method: "POST",
    redirect: "manual",
    headers: {
      "Content-Type": "application/soap+xml; charset=utf-8",
      "User-Agent": "cca-mirror-prober/1.0",
    },
    body: envelope,
  });
  if (!resp.ok) {
    throw new Error(`FE3 SOAP request failed (${resp.status}) for ${action}`);
  }
  const text = await resp.text();
  if (Buffer.byteLength(text, "utf8") > MAX_XML_BYTES) {
    throw new Error(`FE3 SOAP response exceeded ${MAX_XML_BYTES} bytes.`);
  }
  return text;
}

function extractXmlAttr(tag, name) {
  const re = new RegExp(`\\b${name}="([^"]+)"`);
  const match = tag.match(re);
  return match ? decodeXmlEntities(match[1]) : null;
}

export function parseFe3SyncUpdates(rawXml) {
  const decoded = decodeXmlEntities(rawXml);
  const updateIds = [];
  for (const m of decoded.matchAll(/UpdateID="([0-9a-fA-F-]+)"\s+RevisionNumber="(\d+)"/g)) {
    const id = m[1];
    const rev = m[2];
    if (!updateIds.some((u) => u.id === id && u.rev === rev)) {
      updateIds.push({ id, rev });
    }
  }

  const files = [];
  // Match both self-closing `<File .../>` and `<File ...>...</File>` (which may contain `<AdditionalDigest>`).
  const filePattern = /<File\s+([^>]+?)(?:\/>|>([\s\S]*?)<\/File>)/g;
  for (const m of decoded.matchAll(filePattern)) {
    const attrs = m[1];
    const inner = m[2] || "";
    const fileName = extractXmlAttr(attrs, "FileName");
    const digest = extractXmlAttr(attrs, "Digest");
    const digestAlgorithm = extractXmlAttr(attrs, "DigestAlgorithm") || "SHA1";
    const sizeRaw = extractXmlAttr(attrs, "Size");
    const identifier = extractXmlAttr(attrs, "InstallerSpecificIdentifier");
    if (!fileName || !digest) continue;
    const sizeBytes = Number.parseInt(sizeRaw || "", 10);
    let sha256Hex = null;
    if (digestAlgorithm.toUpperCase() === "SHA256") {
      sha256Hex = Buffer.from(digest, "base64").toString("hex");
    } else {
      const addSha256 = inner.match(
        /<AdditionalDigest[^>]*Algorithm="SHA256"[^>]*>([^<]+)<\/AdditionalDigest>/i,
      );
      if (addSha256) {
        sha256Hex = Buffer.from(addSha256[1].trim(), "base64").toString("hex");
      }
    }
    files.push({
      fileName,
      digest,
      digestAlgorithm: digestAlgorithm.toUpperCase(),
      sha256Hex,
      sha1Base64: digestAlgorithm.toUpperCase() === "SHA1" ? digest : null,
      sizeBytes: Number.isSafeInteger(sizeBytes) && sizeBytes > 0 ? sizeBytes : null,
      identifier,
    });
  }
  return { updateIds, files };
}

export function parseFe3FileLocations(rawXml) {
  const locations = [];
  for (const m of String(rawXml || "").matchAll(
    /<FileLocation>\s*<FileDigest>([^<]+)<\/FileDigest>\s*<Url>([^<]+)<\/Url>\s*<\/FileLocation>/g,
  )) {
    locations.push({
      digest: decodeXmlEntities(m[1].trim()),
      url: decodeXmlEntities(m[2].trim()),
    });
  }
  return locations;
}

export async function fetchDisplayCatalogPackage({
  productId,
  architecture = "x64",
  market = "US",
  languages = "en-us",
  fetchImpl = globalThis.fetch,
}) {
  const cleanId = String(productId || "").trim().toUpperCase();
  if (!/^[A-Z0-9]{12}$/.test(cleanId)) {
    throw new Error(`Invalid Microsoft Store productId: ${productId}`);
  }
  const url = `${DISPLAY_CATALOG_BASE}?bigIds=${encodeURIComponent(cleanId)}&market=${encodeURIComponent(market)}&languages=${encodeURIComponent(languages)}&MS-CV=DGU1mcuYo0WMMp+F.1`;
  const resp = await fetchImpl(url, {
    method: "GET",
    redirect: "manual",
    headers: { "User-Agent": "cca-mirror-prober/1.0" },
  });
  if (!resp.ok) {
    throw new Error(`DisplayCatalog fetch failed (${resp.status}) for ${cleanId}`);
  }
  const data = await resp.json();
  const product = data?.Products?.[0];
  const sku = product?.DisplaySkuAvailabilities?.[0]?.Sku;
  const packages = sku?.Properties?.Packages || [];
  const wantArch = String(architecture || "x64").toLowerCase();

  const matching = packages.filter((pkg) => {
    const arches = (pkg.Architectures || []).map((a) => String(a).toLowerCase());
    return arches.includes(wantArch) || arches.includes("neutral");
  });
  const chosen =
    matching.find((p) => /^msix/i.test(String(p.PackageFormat || ""))) ||
    matching[0] ||
    null;
  if (!chosen) {
    throw new Error(`No Microsoft Store package found for ${cleanId} (${architecture})`);
  }
  const wuCategoryId =
    chosen?.FulfillmentData?.WuCategoryId ||
    sku?.Properties?.FulfillmentData?.WuCategoryId ||
    null;
  if (!wuCategoryId) {
    throw new Error(`DisplayCatalog missing WuCategoryId for ${cleanId}`);
  }
  const packageFullName = String(chosen.PackageFullName || "").trim();
  const packageVersion = parsePackageFullNameVersion(packageFullName);
  if (!packageVersion) {
    throw new Error(`Could not parse packageVersion from PackageFullName '${packageFullName}'`);
  }
  return {
    productId: cleanId,
    packageFullName,
    packageVersion,
    wuCategoryId: String(wuCategoryId).trim(),
    packageFormat: String(chosen.PackageFormat || "Msix"),
  };
}

export async function resolveMsStorePackageDownload({
  productId,
  architecture = "x64",
  market = "US",
  languages = "en-us",
  fetchImpl = globalThis.fetch,
  now = new Date(),
}) {
  const catalogPkg = await fetchDisplayCatalogPackage({
    productId,
    architecture,
    market,
    languages,
    fetchImpl,
  });

  const created = now.toISOString();
  const expires = new Date(now.getTime() + 5 * 60 * 1000).toISOString();

  // 1. GetCookie
  const cookieXml = await postSoap(
    FE3_ENDPOINT,
    "http://www.microsoft.com/SoftwareDistribution/Server/ClientWebService/GetCookie",
    "11111111-1111-1111-1111-111111111111",
    `<GetCookie xmlns="http://www.microsoft.com/SoftwareDistribution/Server/ClientWebService">
      <oldCookie><Expiration>2020-01-01T00:00:00Z</Expiration><EncryptedData/></oldCookie>
      <lastChange>2020-01-01T00:00:00Z</lastChange>
      <currentTime>${escapeXml(created)}</currentTime>
      <protocolVersion>1.81</protocolVersion>
    </GetCookie>`,
    { created, expires, fetchImpl },
  );
  const encCookie = (cookieXml.match(/<EncryptedData>([^<]+)<\/EncryptedData>/) || [])[1];
  const expCookie = (cookieXml.match(/<Expiration>([^<]+)<\/Expiration>/) || [])[1];
  if (!encCookie || !expCookie) {
    throw new Error(`FE3 GetCookie response missing EncryptedData/Expiration for ${productId}`);
  }

  const osArch = String(architecture).toLowerCase() === "arm64" ? "ARM64" : "AMD64";
  const deviceAttrs = `E:BranchReadinessLevel=CBB&amp;FlightRing=Retail&amp;OSArchitecture=${osArch}&amp;OSVersion=10.0.22631.1&amp;DeviceFamily=Windows.Desktop`;

  // 2. SyncUpdates
  const syncXml = await postSoap(
    FE3_ENDPOINT,
    "http://www.microsoft.com/SoftwareDistribution/Server/ClientWebService/SyncUpdates",
    "22222222-2222-2222-2222-222222222222",
    `<SyncUpdates xmlns="http://www.microsoft.com/SoftwareDistribution/Server/ClientWebService">
      <cookie><Expiration>${escapeXml(expCookie)}</Expiration><EncryptedData>${escapeXml(encCookie)}</EncryptedData></cookie>
      <parameters>
        <ExpressQuery>false</ExpressQuery>
        <InstalledNonLeafUpdateIDs><int>1</int><int>2</int><int>3</int><int>11</int><int>19</int><int>2359974</int><int>5169044</int><int>8788830</int><int>23110993</int><int>23110994</int><int>59830006</int><int>59830007</int><int>59830008</int><int>60484010</int><int>62450018</int><int>62450019</int><int>62450020</int><int>98959022</int><int>98959023</int><int>98959024</int><int>98959025</int><int>98959026</int><int>129905029</int><int>130040030</int><int>130040031</int><int>130040032</int><int>130040033</int><int>138372035</int><int>138372036</int><int>139536037</int><int>158941041</int><int>158941042</int><int>158941043</int><int>158941044</int></InstalledNonLeafUpdateIDs>
        <SkipSoftwareSync>false</SkipSoftwareSync>
        <NeedTwoGroupOutOfScopeUpdates>true</NeedTwoGroupOutOfScopeUpdates>
        <FilterAppCategoryIds><CategoryIdentifier><Id>${escapeXml(catalogPkg.wuCategoryId)}</Id></CategoryIdentifier></FilterAppCategoryIds>
        <TreatAppCategoryIdsAsInstalled>true</TreatAppCategoryIdsAsInstalled>
        <AlsoPerformRegularSync>false</AlsoPerformRegularSync>
        <ComputerSpec/>
        <ExtendedUpdateInfoParameters><XmlUpdateFragmentTypes><XmlUpdateFragmentType>Extended</XmlUpdateFragmentType></XmlUpdateFragmentTypes><Locales><string>en-US</string></Locales></ExtendedUpdateInfoParameters>
        <ClientPreferredLanguages><string>en-US</string></ClientPreferredLanguages>
        <ProductsParameters><SyncCurrentVersionOnly>false</SyncCurrentVersionOnly><DeviceAttributes>${deviceAttrs}</DeviceAttributes><CallerAttributes>E:Interactive=1&amp;IsSeeker=1&amp;Acquisition=1&amp;SheddingAware=1&amp;Id=Acquisition%3BAppInstall%3B</CallerAttributes><Products/></ProductsParameters>
      </parameters>
    </SyncUpdates>`,
    { created, expires, fetchImpl },
  );

  const { updateIds, files } = parseFe3SyncUpdates(syncXml);
  if (updateIds.length === 0 || files.length === 0) {
    throw new Error(`FE3 SyncUpdates returned no downloadable packages for ${productId}`);
  }

  const targetFile =
    files.find(
      (f) =>
        f.identifier &&
        f.identifier.toLowerCase() === catalogPkg.packageFullName.toLowerCase(),
    ) ||
    files.find(
      (f) =>
        f.identifier &&
        f.identifier.toLowerCase().includes(catalogPkg.packageVersion.toLowerCase()) &&
        /\.(?:msix|msixbundle|appx|appxbundle)$/i.test(f.fileName),
    ) ||
    files.find((f) => /\.(?:msix|msixbundle)$/i.test(f.fileName)) ||
    null;

  if (!targetFile) {
    throw new Error(`FE3 SyncUpdates did not contain matching MSIX entry for ${catalogPkg.packageFullName}`);
  }

  // 3. GetExtendedUpdateInfo2
  const idXml = updateIds
    .map(
      (u) =>
        `<UpdateIdentity><UpdateID>${escapeXml(u.id)}</UpdateID><RevisionNumber>${escapeXml(u.rev)}</RevisionNumber></UpdateIdentity>`,
    )
    .join("");
  const urlXml = await postSoap(
    FE3_SECURED_ENDPOINT,
    "http://www.microsoft.com/SoftwareDistribution/Server/ClientWebService/GetExtendedUpdateInfo2",
    "33333333-3333-3333-3333-333333333333",
    `<GetExtendedUpdateInfo2 xmlns="http://www.microsoft.com/SoftwareDistribution/Server/ClientWebService">
      <updateIDs>${idXml}</updateIDs>
      <infoTypes><XmlUpdateFragmentType>FileUrl</XmlUpdateFragmentType></infoTypes>
      <deviceAttributes>${deviceAttrs}</deviceAttributes>
    </GetExtendedUpdateInfo2>`,
    { created, expires, fetchImpl },
  );

  const locations = parseFe3FileLocations(urlXml);
  const matchedLocation = locations.find((loc) => loc.digest === targetFile.digest);
  if (!matchedLocation) {
    throw new Error(`FE3 GetExtendedUpdateInfo2 missing FileLocation for ${catalogPkg.packageFullName}`);
  }

  const parsedUrl = new URL(matchedLocation.url);
  if (parsedUrl.protocol !== "https:" && parsedUrl.protocol !== "http:") {
    throw new Error(`Unsupported FE3 delivery URL protocol: ${parsedUrl.protocol}`);
  }
  if (!isTrustedMsDeliveryHost(parsedUrl.hostname)) {
    throw new Error(`Refusing unexpected Microsoft Store delivery host: ${parsedUrl.hostname}`);
  }
  if (!targetFile.sha256Hex && !targetFile.sha1Base64) {
    throw new Error(`FE3 file metadata missing cryptographic digest for ${catalogPkg.packageFullName}`);
  }

  return {
    productId: catalogPkg.productId,
    packageFullName: catalogPkg.packageFullName,
    packageVersion: catalogPkg.packageVersion,
    url: matchedLocation.url,
    fileName: targetFile.fileName,
    sizeBytes: targetFile.sizeBytes,
    expectedSha256: targetFile.sha256Hex,
    expectedSha1Base64: targetFile.sha1Base64,
    allowTrustedDeliveryHttp: parsedUrl.protocol === "http:",
  };
}
