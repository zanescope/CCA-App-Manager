// SPDX-License-Identifier: AGPL-3.0-only
function localizeCodexRenderer(locale, messages, providerChunk, providerId, dependency) {
  "use strict";
  providerId ??= "HHvo";
  dependency ??= "hZax";
  if (!process.isMainFrame || location.protocol !== "app:" || location.hostname !== "-") return;
  // These three small ES modules assemble the official dictionaries. Import
  // the selected module before the renderer requests its async factory.
  const loaders = {
    "zh-CN": ["547807.c2ea55f3e6.js", "F4or"],
    "zh-TW": ["635003.9bdba25cff.js", "tsNP"],
    "zh-HK": ["978739.f25b0151eb.js", "H1VU"],
  };
  const [file, id] = loaders[locale] ?? [null, null];
  const { contextBridge } = require("electron");
  if (!contextBridge.executeInMainWorld) return;
  contextBridge.executeInMainWorld({
    args: [file && "app://-/assets/async/" + file, id, messages, "app://-/assets/async/" + providerChunk, providerId, dependency],
    func: function installLocale(url, id, labels, providerUrl, providerId = "HHvo", dependency = "hZax") {
      // The split renderer defaults to English without a remote flag response,
      // even when desktop.localeOverride selects a bundled Chinese dictionary.
      // Only the reviewed locale provider gets this local language switch.
      // Keep its preference resolution, message loader and other settings intact.
      if (providerUrl) import(providerUrl).then(({ __webpack_modules__: factories }) => {
        const provider = factories?.[providerId];
        if (typeof provider !== "function" ||
            !Object.getOwnPropertyDescriptor(factories, providerId)?.writable) return;
        const source = Function.prototype.toString.call(provider);
        if (!source.includes('("' + dependency + '")') || !source.includes('.O("72216192")') ||
            !source.includes('?.get("enable_i18n",!1)') || !source.includes(".CG.localeOverride") ||
            !source.includes('?.get("locale_source","IDE")')) return;
        factories[providerId] = function (module, exports, load) {
          const local = Object.setPrototypeOf(function request(dep) {
            const lib = load(dep);
            if (dep !== dependency || typeof lib?.O !== "function") return lib;
            return { O(key) {
              const settings = lib.O(key);
              if (key !== "72216192") return settings;
              return { get(name, fallback) {
                if (name === "enable_i18n") return true;
                return settings?.get(name, fallback);
              } };
            } };
          }, load);
          return provider.call(this, module, exports, local);
        };
      }).catch(() => { /* Keep the stock provider on an unrecognized renderer. */ });

      function tokenCounts(runtime) {
        // 26.1212.32238. These factories' compact decimal calls are exclusively
        // for token counts. Leave generic charts, credits and exact bills alone.
        if (!runtime?.m || !runtime.f?.j || typeof runtime.u !== "function" ||
            !Object.isExtensible(runtime.f) || runtime.f.ccaTokenCounts) return;
        const chunks = new Map([
          [76875, ["6671f84ec3", "z6Yf"]], // composer context and goal
          [529612, ["8814c7e874", "SozK"]], // goal thumbnail
          [330499, ["26b9fbd051", "gLzt"]], [355627, ["cb765dcdc5", "gLzt"]], // MCP
          [584510, ["c4c1122e76", "Ab4H"]], // profile statistics and activity
          [446288, ["32324eea37", "Adh7"]], [607524, ["d823495a09", "Adh7"]], // profile cards
          [74691, ["59ade281dc", "Adh7"]], [939763, ["41dd34cd1e", "Adh7"]],
          [948289, ["223a6cd218", "Adh7"]],
        ]);
        const decimal = new Intl.NumberFormat("en-US", { maximumFractionDigits: 1 });
        const count = n => Number.isSafeInteger(n) && n >= 0;
        const format = n => n < 10000 ? decimal.format(n)
          : n < 999950 ? decimal.format(n / 1e3) + "K"
          : n < 999950000 ? decimal.format(n / 1e6) + "M" : decimal.format(n / 1e9) + "B";
        const localized = new WeakMap();
        function numbers(intl) {
          if (!intl || typeof intl.formatNumber !== "function" || !/^zh(?:-|$)/i.test(intl.locale)) return intl;
          if (!localized.has(intl)) {
            const formatNumber = (n, options, ...rest) =>
              count(n) && options?.notation === "compact" && options.style == null
                ? format(n) : intl.formatNumber(n, options, ...rest);
            localized.set(intl, Object.create(intl, { formatNumber: { value: formatNumber } }));
          }
          return localized.get(intl);
        }

        function composer(jsx, react) {
          // The native tooltip rounds both numbers to thousands before
          // interpolation. Carry the original values with this React subtree,
          // including its portal, so small counts never have to be reconstructed.
          const key = "composer.contextWindowUsageTooltip";
          const template = labels[key];
          if (!react?.createContext || !template?.includes("{usedTokens}K") ||
              !template.includes("{contextWindow}K")) return jsx;
          const usage = react.createContext(null);
          return { ...jsx, jsx(type, props, reactKey) {
            const node = jsx.jsx(type, props, reactKey);
            if (props?.contextUsage && Object.keys(props).length === 1) {
              return jsx.jsx(usage.Provider, { value: props.contextUsage, children: node }, reactKey);
            }
            if (props?.id !== key) return node;
            return jsx.jsx(usage.Consumer, { children: raw =>
              count(raw?.usedTokens) && count(raw.contextWindow)
                ? template.replace("{usedTokens}K", format(raw.usedTokens))
                  .replace("{contextWindow}K", format(raw.contextWindow))
                : node }, reactKey);
          } };
        }

        const wrapped = new WeakSet();
        function patch(name) {
          const factory = runtime.m[name];
          if (typeof factory !== "function" || wrapped.has(factory) || runtime.c?.[name] ||
              !Object.getOwnPropertyDescriptor(runtime.m, name)?.writable) return;
          function scoped(module, exports, load) {
            // Adapt dependencies only for the reviewed caller. Never replace
            // shared React/Intl exports, the platform formatter or user content.
            const local = Object.setPrototypeOf(function request(dep) {
              const lib = load(dep);
              if (dep === "YTz9" && name === "z6Yf") return composer(lib, load("AVZA"));
              if (dep === "gqQv" && name === "Adh7") {
                return { ...lib, e: (intl, n) => lib.e(numbers(intl), n) };
              }
              if (dep === "oe1D" && typeof lib.A === "function") {
                return { ...lib, A: (...args) => numbers(lib.A(...args)) };
              }
              return lib;
            }, load);
            if (name === "Ab4H") {
              local.d = (target, getters, ...rest) => {
                if (typeof getters?.E !== "function") return load.d(target, getters, ...rest);
                const Stats = props => load("YTz9").jsx(getters.E(), { ...props, intl: numbers(props.intl) });
                return load.d(target, { ...getters, E: () => Stats }, ...rest);
              };
            }
            return factory.call(this, module, exports, local);
          }
          wrapped.add(scoped);
          runtime.m[name] = scoped;
        }
        // Use the renderer's async chunk hook. Do not preload unused screens.
        for (const [chunk, [hash, name]] of chunks) {
          if (runtime.u(chunk) !== "assets/async/" + chunk + "." + hash + ".js") chunks.delete(chunk);
          else patch(name);
        }
        if (chunks.size) runtime.f.ccaTokenCounts = (chunk, pending) => {
          const match = chunks.get(chunk);
          if (match) pending.push(Promise.all(pending).then(() => patch(match[1])).catch(() => {}));
        };
      }

      // Discovered bundles rely entirely on their own dictionary and number formatters.
      if (!url) return;
      import(url).then(({ __webpack_modules__: factories }) => {
        const original = factories?.[id];
        if (typeof original !== "function") return;
        factories[id] = function (module, exports, runtime) {
          try { tokenCounts(runtime); } catch { /* Keep the stock number format on an unknown runtime. */ }
          // Only the selected locale's default export is amended. The
          // original loader still handles gzip, key ordering and errors.
          if (Object.isExtensible(exports) && !Object.hasOwn(exports, "default")) {
            Object.defineProperty(exports, "default", {
              configurable: true,
              set(catalog) {
                Object.defineProperty(this, "default", {
                  value: catalog, enumerable: true, writable: true, configurable: true,
                });
                if (!catalog || Object.isFrozen(catalog)) return;
                for (const [key, text] of Object.entries(labels)) {
                  if (Object.hasOwn(catalog, key) && typeof catalog[key] === "string") catalog[key] = text;
                }
              },
            });
          }
          return original.call(this, module, exports, runtime);
        };
      }).catch(() => { /* Unrecognized renderer: leave its own catalog in place. */ });
    },
  });
}
