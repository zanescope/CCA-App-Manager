//! Optional Windows Desktop bridge. Never install a partial set of hooks on an
//! unfamiliar build. Each operation has an exact inverse for updates/removal.
use super::{ClaudePortalConfig, ParsedAsar, Result};

pub(super) fn enabled(config: &ClaudePortalConfig) -> bool {
    config.allow_mode_relaunch && config.model_endpoint.is_some()
}

const BRIDGE: &str = "globalThis.__ccaClaudeModels";
fn schema_anchor(anchor: &str) -> bool {
    matches!(anchor, "function u2(e,t){" | "function Fb(e,t){")
}
const HOOKS: &[(&str, &str)] = &[
    (",Bn=Nn;if(zn===t.Akn.Auto&&(rn.c(Bn)||Sn.byCopyAlone)", ",Bn=Nn;if(!i&&zn===t.Akn.Auto&&@?.manualDefault(r))zn=t.Akn.Default;if(zn===t.Akn.Auto&&(rn.c(Bn)||Sn.byCopyAlone)"),
    ("function uz(e){if(e?.length){for(let t of[\"haiku\",\"sonnet\",\"opus\"])", "function uz(e){e=@?.probeModels(e)??e;if(e?.length){for(let t of[\"haiku\",\"sonnet\",\"opus\"])"),
    ("let e=M1s[n.default.extname(l)];return f(e?new Response(await(0,p.readFile)(l),", "let e=M1s[n.default.extname(l)];return f(e?new Response((@?.pickerAsset??((_,bytes)=>bytes))(c,await(0,p.readFile)(l)),"),
    ("models:Ors(e,t),...t===\"cowork\"", "models:(@?.picker??(rows=>rows))(Ors(e,t)),...t===\"cowork\""),
    ("Wr=zr({prompt:Ir?Sd(Le,Pr,(()=>f?.initGen!==i)):Le,options:Z})", "Wr=zr({prompt:Ir?Sd(Le,Pr,(()=>f?.initGen!==i)):Le,options:(@?.options(Z)??Z)})"),
    ("e.hY(c,i.tagLabels);let{code:h,stdout:g,apiErrorStatus:_,timedOut:y}", "e.hY(c,i.tagLabels);c=@?.options({env:c,model:r})?.env??c;let{code:h,stdout:g,apiErrorStatus:_,timedOut:y}"),
    ("let r=ZQr(e,t),i=t.thirdParty", "e=@?.settings(e,t)??e;let r=ZQr(e,t),i=t.thirdParty"),
    ("if(!t.thirdParty)return;let n=new Map;for(let t of e.models?.list", "if(!t.thirdParty)return;e=@?.settings(e,t)??e;let n=new Map;for(let t of e.models?.list"),
    ("let e=this.discoveryOffReason();", "await @?.discover(this.creds);let e=this.discoveryOffReason();"),
    ("t({prompt:n,options:r})", "t({prompt:n,options:(@?.options(r)??r)})"),
    ("se({prompt:oe,options:r})", "se({prompt:oe,options:(@?.options(r)??r)})"),
    ("this.sessionModelSettings=new w3e({...this.commonDeps,", "this.sessionModelSettings=new w3e({...this.commonDeps,ccaPause:id=>this.pauseSession(id),"),
    ("await this.applyModelChange(r,i,n?.codeMarker", "await @?.switching(this.deps,e,r,i);await this.applyModelChange(r,i,n?.codeMarker"),
    ("function u2(e,t){", "function u2(e,t){if(e===\"gateway\"&&@?.allows(t))return {ok:true,unverified:false};"),
    ("function Fb(e,t){", "function Fb(e,t){if(e===\"gateway\"&&@?.allows(t))return {ok:true,unverified:false};"),
];

pub(super) fn changes(parsed: &ParsedAsar, install: bool) -> Result<Vec<(String, Vec<u8>)>> {
    let hooks: Vec<_> = HOOKS
        .iter()
        .map(|(a, b)| (*a, b.replace('@', BRIDGE)))
        .collect();
    let mut files = Vec::new();
    let mut counts = vec![0; hooks.len()];
    for entry in parsed.entries() {
        let name = &entry.relative_path;
        if entry.is_symlink
            || entry.unpacked
            || !name.ends_with(".js")
            || !(name.starts_with(".vite/build/index.chunk-")
                || name == ".vite/build/managedConfigSchemas.js")
        {
            continue;
        }
        let Ok(src) = parsed.read_entry_utf8(name) else {
            continue;
        };
        if !install && !src.contains(BRIDGE) && !src.contains("ccaPause:") {
            continue;
        }
        let mut clean = src.clone();
        if src.contains(BRIDGE) || src.contains("ccaPause:") {
            for (a, b) in &hooks {
                if clean.contains(b) {
                    clean = clean.replace(b, a);
                }
            }
        }
        let mut relevant = src != clean;
        for (k, (a, _)) in hooks.iter().enumerate() {
            if schema_anchor(a) == name.ends_with("managedConfigSchemas.js") {
                let n = clean.matches(a).count();
                counts[k] += n;
                relevant |= n > 0;
            }
        }
        if relevant {
            files.push((name.clone(), src, clean));
        }
    }
    let enable = install && counts.iter().all(|&n| n == 1);
    let mut result = Vec::new();
    for (name, src, mut next) in files {
        if enable {
            for (a, b) in &hooks {
                if schema_anchor(a) == name.ends_with("managedConfigSchemas.js") && next.contains(a)
                {
                    next = next.replace(a, b);
                }
            }
        }
        if next != src {
            result.push((name, next.into_bytes()));
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn only_the_build_selected_model_endpoint_activates_the_bridge() {
        let mut raw = serde_json::json!({
            "brandName":"Fixture", "allowModeRelaunch":true, "websiteUrl":null,
        });
        let read = |value| serde_json::from_value::<ClaudePortalConfig>(value).unwrap();
        assert!(!enabled(&read(raw.clone())));
        raw["modelEndpoint"] = "https://api.example.test/v1/models".into();
        assert!(enabled(&read(raw.clone())));
        raw["allowModeRelaunch"] = false.into();
        assert!(!enabled(&read(raw)));
    }

    #[test]
    fn all_or_nothing_and_reversible() {
        let parse = |files: &BTreeMap<String, Vec<u8>>| {
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            for (name, bytes) in files {
                builder.add_file(name, bytes.clone());
            }
            asar_core::parse_asar_bytes(builder.build_bytes().unwrap().0).unwrap()
        };
        let mut files = BTreeMap::new();
        let chunk = ".vite/build/index.chunk-test.js";
        let schema = ".vite/build/managedConfigSchemas.js";
        for &(anchor, _) in HOOKS {
            let path = if schema_anchor(anchor) { schema } else { chunk };
            files
                .entry(path.to_string())
                .or_insert_with(Vec::new)
                .extend_from_slice(anchor.as_bytes());
        }
        let original = files.clone();
        let edits = changes(&parse(&files), true).unwrap();
        assert_eq!(edits.len(), 2);
        files.extend(edits);
        assert!(changes(&parse(&files), true).unwrap().is_empty());
        files.extend(changes(&parse(&files), false).unwrap());
        assert_eq!(files, original);
        files
            .get_mut(chunk)
            .unwrap()
            .extend_from_slice(HOOKS[0].0.as_bytes());
        assert!(changes(&parse(&files), true).unwrap().is_empty());
        files.remove(chunk);
        assert!(changes(&parse(&files), true).unwrap().is_empty());
    }
}
