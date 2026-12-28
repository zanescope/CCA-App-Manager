// SPDX-License-Identifier: AGPL-3.0-only
function localizeCodexRenderer(locale, messages, providerChunk, providerId, dependency, layout) {
  "use strict";
  if (!process.isMainFrame || location.protocol !== "app:" || location.hostname !== "-") return;
  const [file, id] = layout?.loaders?.[locale] ?? [null, null];
  const { contextBridge } = require("electron");
  if (!contextBridge.executeInMainWorld) return;
  contextBridge.executeInMainWorld({
    args: [file && "app://-/assets/async/" + file, id, messages, providerChunk && "app://-/assets/async/" + providerChunk, providerId, dependency, layout],
    func: function installLocale(url, id, labels, providerUrl, providerId, dependency, plan) {
      // Only the structurally identified settings path in this factory gets
      // the local switch. Other settings and shared libraries stay untouched.
      const { selector, getter, english, tokens } = plan;
      const changed = (value, name, fn) => Object.create(value ?? null, { [name]: { value: fn, enumerable: true } });
      if (providerUrl) import(providerUrl).then(({ __webpack_modules__: factories }) => {
        const provider = factories?.[providerId];
        if (typeof provider !== "function" ||
            !Object.getOwnPropertyDescriptor(factories, providerId)?.writable) return;
        const source = Function.prototype.toString.call(provider);
        if (![dependency, getter, selector, "enable_i18n", "locale_source"].every(key => key && source.includes(key))) return;
        factories[providerId] = function (module, exports, load) {
          const local = Object.setPrototypeOf(function request(dep) {
            const lib = load(dep);
            if (dep !== dependency || typeof lib?.[getter] !== "function") return lib;
            return changed(lib, getter, (key, ...rest) => {
              const settings = lib[getter](key, ...rest);
              if (key !== selector) return settings;
              return changed(settings, "get", (name, ...args) => name === "enable_i18n" || settings?.get(name, ...args));
            });
          }, load);
          return provider.call(this, module, exports, local);
        };
      }).catch(() => { /* Leave the stock provider on an unrecognized renderer. */ });

      // Canonical ICU tree, omitting prose only. Keep argument type, plural
      // offset and per-branch scopes, including rich-text and escaped quotes.
      function signature(value) {
        if (typeof value !== "string" || value.length > 65536) return null;
        let i = 0;
        const fail = () => { throw new SyntaxError("Invalid catalog message"); };
        const whitespace = () => { while (/\s/u.test(value[i] ?? "")) ++i; };
        const identifier = s => /^[\p{L}\p{N}_]+$/u.test(s);
        function until(delimiters) {
          const start = i;
          while (i < value.length && !delimiters.includes(value[i])) i++;
          if (i === value.length) fail();
          return value.slice(start, i).trim();
        }
        function argument(depth, plural) {
          const name = until(",{}");
          if (!identifier(name)) fail();
          const delimiter = value[i++];
          if (delimiter === "}") return ["argument", name];
          if (delimiter !== ",") fail();
          const start = i, type = until(",{}");
          if (["number","date","time"].includes(type)) {
            until("{}");
            if (value[i] !== "}") fail();
            const style = value.slice(start,i++).trim();
            if (/,\s*(?:::)?$/.test(style)) fail();
            return ["argument",name,style];
          }
          if (!["plural","select","selectordinal"].includes(type) || value[i++] !== ",") fail();
          whitespace();
          let offset = 0;
          if (type !== "select" && value.startsWith("offset:",i)) {
            i += 7;
            whitespace();
            const n = /^\d+/.exec(value.slice(i))?.[0];
            if (!n || !Number.isSafeInteger(Number(n))) fail();
            offset=Number(n);
            i+=n.length;
          }
          const arms = new Map();
          while (i < value.length) {
            const key = until("{}");
            if (value[i++] === "}") {
              if (key || !arms.has("other")) fail();
              return [type,name,offset,[...arms].sort()];
            }
            if (arms.has(key) || !(identifier(key) || (type !== "select" && /^=-?\d+$/.test(key)))) fail();
            arms.set(key, branch(depth+1, plural || type !== "select", "}"));
          }
          fail();
        }
        function branch(depth, plural, stop) {
          if (depth > 32) fail();
          const nodes = [];
          while (i < value.length) {
            const c = value[i++];
            if (c === "'") {
              if (value[i] === "'") { i++; continue; }
              if (!"{}<>".includes(value[i]) && !(plural && value[i] === "#")) continue;
              while (i < value.length) {
                if (value[i++] !== "'") continue;
                if (value[i] !== "'") break;
                i++;
              }
            } else if (c === "{") nodes.push(argument(depth, plural));
            else if (c === "}") {
              if (stop !== "}") fail();
              return nodes.sort();
            } else if (c === "<" && /^\/?[A-Za-z]/.test(value.slice(i,i+2))) {
              const tag = /^(\/?)([a-zA-Z][\w.-]*)\s*(\/?)>/.exec(value.slice(i));
              if (!tag) fail();
              i += tag[0].length;
              if (tag[1]) {
                if (tag[3] || tag[2] !== stop) fail();
                return nodes.sort();
              }
              nodes.push(tag[3] ? ["self",tag[2]] : ["tag",tag[2],branch(depth+1,plural,tag[2])]);
            } else if (plural && c === "#") nodes.push(["#"]);
            else if (c === "%" || c === "$") {
              const match=/^(?:%(?:\d+\$)?[sdifuxXo]|\$\d+)/.exec(value.slice(i-1));
              if (match) { nodes.push(["token",match[0]]); i+=match[0].length-1; }
            }
          }
          if (stop) fail();
          return nodes.sort();
        }
        try { return JSON.stringify(branch(0,false,null)); } catch { return null; }
      }
      const safe = Object.create(null);
      for (const [key, text] of Object.entries(labels ?? {})) {
        if (!Object.hasOwn(english ?? {}, key)) continue;
        const original = english[key];
        const expected = signature(original);
        if (expected) safe[key] = expected === signature(text) ? text : original;
      }

      function tokenCounts(runtime) {
        if (!runtime?.m || !runtime.f?.j || typeof runtime.u !== "function" ||
            !Object.isExtensible(runtime.f) || runtime.f.ccaTokenCounts || !tokens?.length) return;
        const chunks = new Map(tokens.map(role => [role.chunk, role]));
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
          const template = safe[key];
          if (!react?.createContext || !template?.includes("{usedTokens}K") ||
              !template.includes("{contextWindow}K") ||
              /[{}<>'#]/.test(template.replace("{usedTokens}K", "").replace("{contextWindow}K", ""))) return jsx;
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
        function patch(role) {
          const { name, intl, composer: context, card, stats } = role;
          const factory = runtime.m[name];
          if (typeof factory !== "function" || wrapped.has(factory) || runtime.c?.[name] ||
              !Object.getOwnPropertyDescriptor(runtime.m, name)?.writable) return;
          function scoped(module, exports, load) {
            const local = Object.setPrototypeOf(function request(dep) {
              const lib = load(dep);
              if (context && dep === context[0]) return composer(lib, load(context[1]));
              if (card && dep === card[0] && typeof lib?.[card[1]] === "function") {
                return changed(lib, card[1], (instance, n) => lib[card[1]](numbers(instance), n));
              }
              if (intl && dep === intl[0] && typeof lib?.[intl[1]] === "function") {
                return changed(lib, intl[1], (...args) => numbers(lib[intl[1]](...args)));
              }
              return lib;
            }, load);
            if (stats) {
              local.d = (target, getters, ...rest) => {
                const [jsx, key] = stats;
                if (typeof getters?.[key] !== "function") return load.d(target, getters, ...rest);
                const Stats = props => load(jsx).jsx(getters[key](), { ...props, intl: numbers(props.intl) });
                return load.d(target, { ...getters, [key]: () => Stats }, ...rest);
              };
            }
            return factory.call(this, module, exports, local);
          }
          wrapped.add(scoped);
          runtime.m[name] = scoped;
        }
        for (const [chunk, role] of chunks) {
          if (runtime.u(chunk) !== "assets/async/" + role.file) chunks.delete(chunk);
          else patch(role);
        }
        if (chunks.size) runtime.f.ccaTokenCounts = (chunk, pending) => {
          const role = chunks.get(chunk);
          if (role) pending.push(Promise.all(pending).then(() => patch(role)).catch(() => {}));
        };
      }

      if (!url) return;
      import(url).then(({ __webpack_modules__: factories }) => {
        const original = factories?.[id];
        if (typeof original !== "function" || !Object.getOwnPropertyDescriptor(factories, id)?.writable) return;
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
                for (const [key, text] of Object.entries(safe)) {
                  const descriptor = Object.getOwnPropertyDescriptor(catalog, key);
                  if (descriptor?.writable && typeof descriptor.value === "string") catalog[key] = text;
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
