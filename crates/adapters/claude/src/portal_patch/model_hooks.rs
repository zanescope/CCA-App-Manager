//! Optional Windows Desktop bridge. Never install a partial set of hooks on an
//! unfamiliar build. Each operation has an exact inverse for updates/removal.
mod semantic;
use super::{ClaudePortalConfig, ParsedAsar, Result};

pub(super) fn enabled(config: &ClaudePortalConfig) -> bool {
    config.allow_mode_relaunch && config.model_endpoint.is_some()
}

const BRIDGE: &str = "globalThis.__ccaClaudeModels";
fn schema_anchor(anchor: &str) -> bool {
    matches!(
        anchor,
        "function u2(e,t){" | "function Fb(e,t){" | "function Lx(e,t){" | "function rE(e,t){"
    )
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

// Desktop 19.9903 has the same provider and session lifecycle, but the CLI
// probe and model picker have different call sites. Never mix individual
// fragments from the two builds. A partial match must leave the host native.
const CLASSIC_HOOKS: &[(&str, &str)] = &[
    ("let yn=sn;if(vn===t.Nun.Auto&&($n.d(yn)||Ht.byCopyAlone)", "let yn=sn;if(!a&&vn===t.Nun.Auto&&@?.manualDefault(i))vn=t.Nun.Default;if(vn===t.Nun.Auto&&($n.d(yn)||Ht.byCopyAlone)"),
    ("function oY(e){if(e?.length){for(let t of[\"haiku\",\"sonnet\",\"opus\"])", "function oY(e){e=@?.probeModels(e)??e;if(e?.length){for(let t of[\"haiku\",\"sonnet\",\"opus\"])"),
    ("let e=R4o[n.default.extname(l)];return f(e?new Response(await(0,m.readFile)(l),", "let e=R4o[n.default.extname(l)];return f(e?new Response((@?.pickerAsset??((_,bytes)=>bytes))(c,await(0,m.readFile)(l)),"),
    ("id:t,models:aGo(e,t)", "id:t,models:(@?.picker??(rows=>rows))(aGo(e,t))"),
    ("Z=kr({prompt:Dr?Bf(Fe,Er,(()=>m?.initGen!==s)):Fe,options:K})", "Z=kr({prompt:Dr?Bf(Fe,Er,(()=>m?.initGen!==s)):Fe,options:(@?.options(K)??K)})"),
    ("c=await p(g,[\"-p\",\".\",\"--model\",S,\"--tools\",\"\"],{env:o,cwd:E,", "c=await p(g,[\"-p\",\".\",\"--model\",S,\"--tools\",\"\"],{env:(@?.options({env:o,model:S})?.env??o),cwd:E,"),
    ("let r=WNr(e,t),i=t.thirdParty", "e=@?.settings(e,t)??e;let r=WNr(e,t),i=t.thirdParty"),
    HOOKS[7],
    HOOKS[8],
    HOOKS[9],
    ("ie({prompt:re,options:r})", "ie({prompt:re,options:(@?.options(r)??r)})"),
    ("this.sessionModelSettings=new Vbe({getSession:(...e)=>this.sessions.get(...e),", "this.sessionModelSettings=new Vbe({ccaPause:id=>this.pauseSession(id),getSession:(...e)=>this.sessions.get(...e),"),
    ("await this.applyModelChange(i,a,r?.codeMarker", "await @?.switching(this.deps,e,i,a);await this.applyModelChange(i,a,r?.codeMarker"),
    ("function Lx(e,t){", "function Lx(e,t){if(e===\"gateway\"&&@?.allows(t))return {ok:true,unverified:false};"),
    ("function rE(e,t){", "function rE(e,t){if(e===\"gateway\"&&@?.allows(t))return {ok:true,unverified:false};"),
];

pub(super) struct ModelPlan {
    pub active: bool,
    pub shadowed: bool,
    pub edits: Vec<(String, Vec<u8>)>,
}

// A fully patched host and an unsupported host can both need zero edits.
// Keep the capability decision separate from the list of pending changes.
pub(super) fn plan(parsed: &ParsedAsar, install: bool) -> Result<ModelPlan> {
    crate::syntax::worker(|| plan_inner(parsed, install))
}

fn plan_inner(parsed: &ParsedAsar, install: bool) -> Result<ModelPlan> {
    let profiles = [("V1", HOOKS), ("V19", CLASSIC_HOOKS)].map(|(tag, hooks)| {
        hooks
            .iter()
            .enumerate()
            .map(|(index, (a, b))| {
                let legacy = b.replace('@', BRIDGE);
                let marker = format!("CCA_MODEL_HOOK_{tag}_{index}");
                let current = format!("/*{marker}_BEGIN*/{legacy}/*{marker}_END*/");
                (*a, legacy, current)
            })
            .collect::<Vec<_>>()
    });
    let mut files = Vec::new();
    let mut counts = profiles.each_ref().map(|hooks| vec![0; hooks.len()]);
    let mut sites = [0usize; semantic::SLOTS + 1];
    let mut complete = true;
    let mut shadowed = false;
    for entry in parsed.entries() {
        let name = &entry.relative_path;
        let Some(module) = name.strip_prefix(".vite/build/") else {
            continue;
        };
        if module.contains('/')
            || !module
                .rsplit_once('.')
                .is_some_and(|(_, ext)| matches!(ext, "js" | "mjs" | "cjs"))
        {
            continue;
        }
        let legacy = name.starts_with(".vite/build/index.chunk-")
            || name == ".vite/build/managedConfigSchemas.js";
        if entry.is_symlink || entry.unpacked {
            complete &= !legacy;
            continue;
        }
        let Ok(src) = parsed.read_entry_utf8(name) else {
            complete &= !legacy;
            continue;
        };
        let managed =
            src.contains("CCA_MODEL_HOOK_") || src.contains(BRIDGE) || src.contains("ccaPause:");
        if !install && !managed {
            continue;
        }
        let mut clean = if managed {
            semantic::clean(&src)?
        } else {
            src.clone()
        };
        if managed {
            for (a, _, current) in profiles.iter().flatten() {
                clean = clean.replace(current, a);
            }
            // Only the original profile was ever shipped without markers.
            for (a, legacy, _) in &profiles[0] {
                clean = clean.replace(legacy, a);
            }
            if clean.contains("CCA_MODEL_HOOK_") {
                return Err(crate::ClaudeError::InvalidPack(
                    "模型选择器哨兵版本不受支持或已损坏。".into(),
                ));
            }
        }
        let mut positions = Vec::new();
        if install && legacy {
            for (hooks, totals) in profiles.iter().zip(&mut counts) {
                for (k, (a, _, _)) in hooks.iter().enumerate() {
                    if schema_anchor(a) == name.ends_with("managedConfigSchemas.js") {
                        for (offset, _) in clean.match_indices(a) {
                            totals[k] += 1;
                            positions.push(offset);
                        }
                    }
                }
            }
        }
        let mut edits = Vec::new();
        if install && (!positions.is_empty() || semantic::candidate(&clean)) {
            let arena = oxc_allocator::Allocator::default();
            if let Some(script) = crate::syntax::script(&arena, &clean) {
                complete &= positions.iter().all(|&offset| {
                    script
                        .tokens
                        .binary_search_by_key(&offset, |t| t.start() as usize)
                        .is_ok()
                });
                edits = semantic::sites(&clean, &script);
                for site in &edits {
                    sites[site.slot] += 1
                }
            } else {
                complete = false;
            }
        }
        if !edits.is_empty() || !positions.is_empty() || clean != src {
            files.push((name.clone(), src, clean, edits, legacy));
        }
    }
    let mut matched = profiles
        .iter()
        .zip(counts)
        .filter(|(_, totals)| install && complete && totals.iter().all(|&n| n == 1));
    let selected = matched
        .next()
        .filter(|_| matched.next().is_none())
        .map(|p| p.0);
    // The title CLI takes precedence in the modern bridge. Its dedicated
    // connection test must continue using the native primary identity.
    if sites[semantic::TITLE] == 0 {
        sites[semantic::TITLE] = sites[semantic::SELF_TEST];
    } else {
        for (_, _, _, edits, _) in &mut files {
            edits.retain(|site| site.slot != semantic::SELF_TEST);
        }
    }
    let dynamic =
        selected.is_none() && complete && sites[..semantic::SLOTS].iter().all(|&n| n == 1);
    let mut active = selected.is_some() || dynamic;
    let mut next_files = Vec::new();
    if active {
        for (name, _, clean, edits, legacy) in &files {
            let next = if let Some(hooks) = selected {
                let mut text = clean.clone();
                if *legacy {
                    for (a, _, b) in hooks {
                        if schema_anchor(a) == name.ends_with("managedConfigSchemas.js")
                            && text.contains(a)
                        {
                            text = text.replace(a, b);
                        }
                    }
                }
                text
            } else if edits.is_empty() {
                clean.clone()
            } else if let Some(text) = semantic::patch(clean, edits) {
                text
            } else {
                active = false;
                break;
            };
            if next != *clean && crate::syntax::bytecode(parsed, name) {
                shadowed = true;
                active = false;
                break;
            }
            next_files.push(next);
        }
    }
    let mut result = Vec::new();
    let mut computed = next_files.into_iter();
    for (name, src, clean, _, _) in files {
        let next = if active {
            computed
                .next()
                .ok_or_else(|| crate::ClaudeError::InvalidPack("模型桥接计划不完整。".into()))?
        } else {
            clean
        };
        if next != src {
            result.push((name, next.into_bytes()));
        }
    }
    Ok(ModelPlan {
        active,
        edits: result,
        shadowed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn changes(parsed: &ParsedAsar, install: bool) -> Result<Vec<(String, Vec<u8>)>> {
        Ok(plan(parsed, install)?.edits)
    }

    #[test]
    fn renamed_semantic_groups_are_atomic_reversible_and_bytecode_aware() {
        let modules = [
            (
                ".vite/build/main-Future.js",
                r#"
            async function dispatch(config, saved, current){
                let mode = config.permissionModeProvisional ? saved?.permissionMode ?? state ?? types.Mode.Default : state;
                if(mode===types.Mode.Auto && (test() || flags.byCopyAlone)){}
                const result=spawn({prompt:a?convert(value,ctx,()=>current?.initGen!==expected):value,options:flags});
                const uuidDenyRule = guard; let x=go({prompt:p,options:opts}); x.noteHooks();
                const behindLauncher = started; const y=send({prompt:q, options:options}); if(hostGone) return;
            }
            function probe(catalog){if(catalog?.length){for(let key of ['haiku','sonnet','opus']){const matches=catalog.filter(row=>row.name.toLowerCase().includes(key))}}}
            async function asset(url){try {let type=types[path.default.extname(filename)];return send(type?new Response(await(0,fs.readFile)(filename),{headers:{'Content-Type':type}}):null)}catch{}return url.startsWith('/assets/')}
            function picker(profile){return groups.map(key=>({id:key,models:makeRows(profile,key),...key==='cowork'&&profile.offersAutoModel}))}
            async function cli(){const value=await invoke(file,['-p','.','--model',model,'--tools',''],{env:vars,cwd:dir,timeoutMs:ms,paidBy:user,proxyTargetHost:proxy})}
            function settings(profile,target){let result=build(profile,target),id=target.thirdParty||target.managesProviderRouting?null:find(profile.authentication.forceLoginOrgUUID)}
            function list(profile,target){if(!target.thirdParty)return;let output=new Map;for(let row of profile.models?.list??[]){row.maxEffort}}
            class Service{
                async discover(){let reason=this.discoveryOffReason();this.models?.discoveryEnabled;this.provider.credentialSource;}
                start(){this.sessionModelSettings=new Settings({...this.commonDeps,inFlightStartsHasStartInFlight:guard})}
                async change(session,req){let next=this.resolveModel(req,'set_model',session);if(next===void 0)return;await this.applyModelChange(prev,next,marker?.codeMarker===!0,marker?.ownAsk===!0)}
            }"#,
            ),
            (
                ".vite/build/schema-future.mjs",
                r#"
            function check(provider,name){if(provider===void 0||matcher.test(name.toLowerCase()))return{ok:!0};switch(provider){case'anthropic':case'anthropicAws':case'anthropicGoogleCloud':return false}}
            function validate(provider,name){if(test.test(name.trim().toLowerCase()))return{ok:!1,why:'tier_alias'};if(!check(provider))return valid(name)&&!invalid(name)?{ok:!1,why:'not_anthropic'}:{ok:!0,unverified:!1}}"#,
            ),
        ];
        let files = modules
            .map(|(path, source)| (path.to_owned(), source.as_bytes().to_vec()))
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let parse = |files: &BTreeMap<String, Vec<u8>>| {
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            for (name, bytes) in files {
                builder.add_file(name, bytes.clone());
            }
            asar_core::parse_asar_bytes(builder.build_bytes().unwrap().0).unwrap()
        };
        let mut installed = files.clone();
        let result = plan(&parse(&files), true).unwrap();
        assert!(result.active);
        installed.extend(result.edits);
        let body = std::str::from_utf8(&installed[modules[0].0]).unwrap();
        assert!(
            body.contains("settings(profile,target)")
                && body.contains("model:model")
                && body.contains("switching(this.deps,session,prev,next)")
        );
        assert!(changes(&parse(&installed), true).unwrap().is_empty());
        installed.extend(changes(&parse(&installed), false).unwrap());
        assert_eq!(installed, files);
        for replacement in [
            "// fake\n",
            "/* this.sessionModelSettings= */",
            "this.other=",
        ] {
            let mut mixed = files.clone();
            mixed.insert(
                modules[0].0.into(),
                modules[0]
                    .1
                    .replace("this.sessionModelSettings=", replacement)
                    .into_bytes(),
            );
            assert!(!plan(&parse(&mixed), true).unwrap().active);
        }
        // The title CLI and native credential self-test coexist. Only the
        // title generator inherits the selected model route in this host.
        let title = r#"async function title(){
            host.tag(vars,owner.tagLabels);
            let {code:rc,stdout:out,apiErrorStatus:status,timedOut:timed}=await run(cli,
              args(titleModel,prefs.flagSettings,flags),{env:vars,cwd:prefs.hostDir,stdin:input,timeoutMs:ms})
        }"#;
        let title_path = ".vite/build/title-Future.js".to_owned();
        let mut modern = files.clone();
        modern.insert(title_path.clone(), title.as_bytes().to_vec());
        let mut paired = modern.clone();
        let plan_modern = plan(&parse(&modern), true).unwrap();
        assert!(plan_modern.active);
        paired.extend(plan_modern.edits);
        assert!(!std::str::from_utf8(&paired[modules[0].0])
            .unwrap()
            .contains("model:model"));
        assert!(std::str::from_utf8(&paired[&title_path])
            .unwrap()
            .contains("model:titleModel"));
        assert!(changes(&parse(&paired), true).unwrap().is_empty());
        paired.extend(changes(&parse(&paired), false).unwrap());
        assert_eq!(paired, modern);
        modern.insert(
            ".vite/build/title-Other.js".into(),
            title.as_bytes().to_vec(),
        );
        assert!(!plan(&parse(&modern), true).unwrap().active);
        let mut shadowed = files;
        shadowed.insert(".vite/build/main-Future.jsc".into(), vec![0xff]);
        let result = plan(&parse(&shadowed), true).unwrap();
        assert!(!result.active && result.edits.is_empty());
    }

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

    // The hooks match fragments inside minified functions. Keep their
    // surrounding code syntactically valid for executable-token checks.
    fn fixture(index: usize, fragment: &str) -> String {
        let (before, after) = match index {
            0 => ("let x=1", "){}"),
            1 => ("", "{}}}"),
            2 => ("", "{}):null);"),
            3 => ("const obj={", "};"),
            5 => ("", "=result;"),
            7 => ("", "??[]){}"),
            11 => ("", "});"),
            12 => ("", ");"),
            13 | 14 => ("", "}"),
            _ => ("", ";"),
        };
        format!("async function f{index}(){{{before}{fragment}{after}}}\n")
    }

    #[test]
    fn classic_profile_must_match_as_a_unit_and_round_trip() {
        let chunk = ".vite/build/index.chunk-classic.js";
        let schema = ".vite/build/managedConfigSchemas.js";
        let mut original = BTreeMap::<String, Vec<u8>>::new();
        for (index, &(anchor, _)) in CLASSIC_HOOKS.iter().enumerate() {
            let file = if schema_anchor(anchor) { schema } else { chunk };
            let js = match index {
                0 => format!("function start(){{{anchor}){{}}}}\n"),
                3 => format!("function pick(){{return {{{anchor}}}}}\n"),
                5 => format!("async function probe(){{let {anchor}timeoutMs:r}})}}\n"),
                _ => fixture(index, anchor),
            };
            original
                .entry(file.to_string())
                .or_default()
                .extend(js.bytes());
        }
        let parse = |files: &BTreeMap<String, Vec<u8>>| {
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            for (name, bytes) in files {
                builder.add_file(name, bytes.clone());
            }
            asar_core::parse_asar_bytes(builder.build_bytes().unwrap().0).unwrap()
        };
        let mut installed = original.clone();
        let result = plan(&parse(&original), true).unwrap();
        assert!(result.active);
        installed.extend(result.edits);
        assert!(changes(&parse(&installed), true).unwrap().is_empty());
        installed.extend(changes(&parse(&installed), false).unwrap());
        assert_eq!(installed, original);
        for (idx, &(anchor, _)) in CLASSIC_HOOKS.iter().enumerate() {
            let path = if schema_anchor(anchor) { schema } else { chunk };
            let js = std::str::from_utf8(&original[path]).unwrap();
            for replacement in ["", HOOKS[idx].0] {
                if replacement == anchor {
                    continue;
                }
                let mut mixed = original.clone();
                mixed.insert(
                    path.to_string(),
                    js.replace(anchor, replacement).into_bytes(),
                );
                let result = plan(&parse(&mixed), true).unwrap();
                assert!(!result.active && result.edits.is_empty(), "hook {idx}");
            }
        }
        // Two otherwise valid profiles in one bundle leave the active
        // call sites ambiguous. Do not guess which path owns the session.
        let mut ambiguous = original;
        for (idx, &(anchor, _)) in HOOKS.iter().enumerate() {
            if CLASSIC_HOOKS[idx].0 != anchor {
                let path = if schema_anchor(anchor) { schema } else { chunk };
                ambiguous
                    .get_mut(path)
                    .unwrap()
                    .extend(fixture(idx, anchor).bytes());
            }
        }
        let result = plan(&parse(&ambiguous), true).unwrap();
        assert!(!result.active && result.edits.is_empty());
    }

    #[test]
    fn each_hook_has_a_versioned_inverse_and_legacy_bytes_are_preserved() {
        let mut raw = BTreeMap::<String, Vec<u8>>::new();
        let mut old = raw.clone();
        let mut tagged = raw.clone();
        for (index, &(anchor, template)) in HOOKS.iter().enumerate() {
            let path = if schema_anchor(anchor) {
                ".vite/build/managedConfigSchemas.js"
            } else {
                ".vite/build/index.chunk-golden.js"
            };
            let legacy = template.replace('@', BRIDGE);
            raw.entry(path.into())
                .or_default()
                .extend_from_slice(fixture(index, anchor).as_bytes());
            old.entry(path.into())
                .or_default()
                .extend_from_slice(fixture(index, &legacy).as_bytes());
            tagged.entry(path.into()).or_default().extend_from_slice(
                fixture(
                    index,
                    &format!(
                    "/*CCA_MODEL_HOOK_V1_{index}_BEGIN*/{legacy}/*CCA_MODEL_HOOK_V1_{index}_END*/"
                ),
                )
                .as_bytes(),
            );
        }
        let parse = |files: &BTreeMap<String, Vec<u8>>| {
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            for (name, bytes) in files {
                builder.add_file(name, bytes.clone());
            }
            asar_core::parse_asar_bytes(builder.build_bytes().unwrap().0).unwrap()
        };
        let edits = |files: &BTreeMap<String, Vec<u8>>, enabled| {
            changes(&parse(files), enabled)
                .unwrap()
                .into_iter()
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(edits(&raw, true), tagged);
        assert_eq!(edits(&old, false), raw);
        assert_eq!(edits(&old, true), tagged);
        assert_eq!(edits(&tagged, false), raw);
        assert!(edits(&tagged, true).is_empty());
        let file = tagged.values_mut().next().unwrap();
        file.truncate(file.len() - 10);
        assert!(changes(&parse(&tagged), false).is_err());
        assert!(changes(&parse(&tagged), true).is_err());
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
        for (index, &(anchor, _)) in HOOKS.iter().enumerate() {
            let path = if schema_anchor(anchor) { schema } else { chunk };
            files
                .entry(path.to_string())
                .or_insert_with(Vec::new)
                .extend_from_slice(fixture(index, anchor).as_bytes());
        }
        let original = files.clone();
        assert!(plan(&parse(&files), true).unwrap().active);
        for fake in ["/*function u2(e,t){*/", "'function u2(e,t){';"] {
            let mut future = files.clone();
            let data = String::from_utf8(future[schema].clone()).unwrap();
            future.insert(
                schema.into(),
                data.replace("function u2(e,t){}", fake).into_bytes(),
            );
            assert!(!plan(&parse(&future), true).unwrap().active);
        }
        assert!(!plan(&parse(&files), false).unwrap().active);
        let mut unreadable = files.clone();
        unreadable.insert(".vite/build/index.chunk-future.js".into(), vec![0xff]);
        assert!(!plan(&parse(&unreadable), true).unwrap().active);
        let edits = changes(&parse(&files), true).unwrap();
        assert_eq!(edits.len(), 2);
        files.extend(edits);
        assert!(plan(&parse(&files), true).unwrap().active);
        assert!(changes(&parse(&files), true).unwrap().is_empty());

        // An update may replace the main chunk but retain the patched
        // schema. A recognizable schema alone cannot enable model routing.
        let mut mixed = files.clone();
        let mut updated = original.clone();
        let reduced = HOOKS.iter().find(|(a, _)| !schema_anchor(a)).unwrap().0;
        for bundle in [&mut mixed, &mut updated] {
            bundle.insert(chunk.to_string(), reduced.as_bytes().to_vec());
        }
        mixed.extend(changes(&parse(&mixed), true).unwrap());
        assert_eq!(mixed, updated);
        assert!(!plan(&parse(&mixed), true).unwrap().active);
        assert!(changes(&parse(&mixed), true).unwrap().is_empty());
        mixed.insert(chunk.to_string(), original[chunk].clone());
        mixed.extend(changes(&parse(&mixed), true).unwrap());
        assert_eq!(mixed, files);

        files.extend(changes(&parse(&files), false).unwrap());
        assert_eq!(files, original);
        files
            .get_mut(chunk)
            .unwrap()
            .extend_from_slice(HOOKS[0].0.as_bytes());
        assert!(changes(&parse(&files), true).unwrap().is_empty());
        assert!(!plan(&parse(&files), true).unwrap().active);
        files.remove(chunk);
        assert!(changes(&parse(&files), true).unwrap().is_empty());
    }
}
