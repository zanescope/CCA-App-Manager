//! Resolve a complete set of model call sites in the executable token stream
//! of a valid Oxc program. Capture local identifiers from the same expression;
//! never assume that a minifier assigned a binding its name from a prior build.
use super::BRIDGE;
use crate::{ClaudeError, Result};
use oxc_allocator::Allocator;
use oxc_parser::ParserReturn;

const TAG: &str = "CCA_MODEL_HOOK_V1_SITE_";
pub(super) const SLOTS: usize = 15;
pub(super) const TITLE: usize = 5;
pub(super) const SELF_TEST: usize = SLOTS;

pub(super) struct Site {
    pub slot: usize,
    before: usize,
    after: usize,
    prefix: String,
    suffix: String,
}
struct Host<'a, 'p> {
    text: &'a str,
    tree: &'p ParserReturn<'a>,
}

impl<'a> Host<'a, '_> {
    fn at(&self, i: usize) -> &'a str {
        self.tree
            .tokens
            .get(i)
            .map_or("", |t| t.span().source_text(self.text))
    }
    fn is(&self, i: usize, expected: &str) -> bool {
        let Some(t) = self.tree.tokens.get(i) else {
            return false;
        };
        if expected == "$" {
            return t.kind().is_identifier();
        }
        let token = self.at(i);
        if let Some(word) = expected.strip_prefix('@') {
            return token.len() == word.len() + 2
                && token.starts_with(['\'', '"'])
                && &token[1..token.len() - 1] == word;
        }
        token == expected
    }
    fn matches(&self, i: usize, shape: &[&str]) -> bool {
        shape
            .iter()
            .enumerate()
            .all(|(n, part)| self.is(i + n, part))
    }
    fn find(&self, i: usize, count: usize, shape: &[&str]) -> Option<usize> {
        (i..(i + count).min(self.tree.tokens.len())).find(|&j| self.matches(j, shape))
    }
    fn near(&self, i: usize, count: usize, word: &str) -> bool {
        self.find(i, count, &[word]).is_some()
    }
    fn insert(&self, slot: usize, i: usize, text: String) -> Site {
        let pos = self.tree.tokens[i].start() as usize;
        Site {
            slot,
            before: pos,
            after: pos,
            prefix: text,
            suffix: String::new(),
        }
    }
    fn wrap(&self, slot: usize, i: usize, last: usize, prefix: String, suffix: String) -> Site {
        Site {
            slot,
            before: self.tree.tokens[i].start() as usize,
            after: self.tree.tokens[last].end() as usize,
            prefix,
            suffix,
        }
    }

    fn defaults(&self, i: usize) -> Option<Site> {
        if i < 4
            || !self.matches(
                i - 4,
                &[
                    "$",
                    "=",
                    "$",
                    ".",
                    "permissionModeProvisional",
                    "?",
                    "$",
                    "?.",
                    "permissionMode",
                    "??",
                ],
            )
        {
            return None;
        }
        let mode = self.at(i - 4);
        let test = self.find(
            i + 6,
            90,
            &[
                "if", "(", mode, "===", "$", ".", "$", ".", "Auto", "&&", "(",
            ],
        )?;
        let kind = format!("{}.{}", self.at(test + 4), self.at(test + 6));
        if !self.near(test, 32, "byCopyAlone") || !self.near(i, test - i, "Default") {
            return None;
        }
        Some(self.insert(
            0,
            test,
            format!(
                "if(!{}&&{mode}==={kind}.Auto&&{BRIDGE}?.manualDefault({})){mode}={kind}.Default;",
                self.at(i + 2),
                self.at(i - 2)
            ),
        ))
    }

    fn function(&self, i: usize) -> Option<Site> {
        if !self.matches(i, &["function", "$", "(", "$"]) {
            return None;
        }
        let arg = self.at(i + 3);
        if self.matches(
            i + 4,
            &[
                ")", "{", "if", "(", arg, "?.", "length", ")", "{", "for", "(", "let", "$", "of",
                "[", "@haiku", ",", "@sonnet", ",", "@opus", "]", ")", "{",
            ],
        ) && self.find(i + 27, 10, &[arg, ".", "filter", "("]).is_some()
            && self.near(i + 27, 24, "name")
        {
            return Some(self.insert(
                1,
                i + 6,
                format!("{arg}={BRIDGE}?.probeModels({arg})??{arg};"),
            ));
        }
        if !self.matches(i + 4, &[",", "$", ")", "{", "if", "("]) {
            return None;
        }
        let model = self.at(i + 5);
        let slot = if self.matches(
            i + 10,
            &[
                arg,
                "===",
                "void",
                "0",
                "||",
                "$",
                ".",
                "test",
                "(",
                model,
                ".",
                "toLowerCase",
                "(",
                ")",
                ")",
                ")",
            ],
        ) && self
            .find(
                i + 26,
                14,
                &[
                    "switch",
                    "(",
                    arg,
                    ")",
                    "{",
                    "case",
                    "@anthropic",
                    ":",
                    "case",
                    "@anthropicAws",
                    ":",
                    "case",
                    "@anthropicGoogleCloud",
                ],
            )
            .is_some()
        {
            13
        } else if self.matches(
            i + 10,
            &[
                "$",
                ".",
                "test",
                "(",
                model,
                ".",
                "trim",
                "(",
                ")",
                ".",
                "toLowerCase",
                "(",
                ")",
                ")",
                ")",
            ],
        ) && self.near(i + 25, 14, "@tier_alias")
            && self.near(i + 25, 54, "@not_anthropic")
        {
            14
        } else {
            return None;
        };
        Some(self.insert(slot,i+8,format!("if({arg}===\"gateway\"&&{BRIDGE}?.allows({model}))return {{ok:true,unverified:false}};")))
    }

    fn response(&self, i: usize) -> Option<Site> {
        if !self.matches(
            i,
            &[
                "Response",
                "(",
                "await",
                "(",
                "0",
                ",",
                "$",
                ".",
                "readFile",
                ")",
                "(",
                "$",
                ")",
                ",",
                "{",
                "headers",
                ":",
                "{",
                "@Content-Type",
                ":",
                "$",
            ],
        ) {
            return None;
        }
        let path = self.at(i + 11);
        self.find(i.saturating_sub(28), 28, &["extname", "(", path, ")"])?;
        let get = self.find(
            i + 21,
            48,
            &["return", "$", ".", "startsWith", "(", "@/assets/", ")"],
        )?;
        Some(self.wrap(
            2,
            i + 2,
            i + 12,
            format!(
                "({BRIDGE}?.pickerAsset??((_,bytes)=>bytes))({},",
                self.at(get + 1)
            ),
            ")".into(),
        ))
    }

    fn rows(&self, i: usize) -> Option<Site> {
        if i < 5
            || !self.matches(
                i - 5,
                &[
                    "{",
                    "id",
                    ":",
                    "$",
                    ",",
                    "models",
                    ":",
                    "$",
                    "(",
                    "$",
                    ",",
                    self.at(i - 2),
                    ")",
                ],
            )
        {
            return None;
        }
        if !self.near(i.saturating_sub(18), 18, "map")
            || !(self.near(i, 25, "offersAutoModel")
                || self.near(i.saturating_sub(28), 28, "@1M context window"))
        {
            return None;
        }
        Some(self.wrap(
            3,
            i + 2,
            i + 7,
            format!("({BRIDGE}?.picker??(rows=>rows))("),
            ")".into(),
        ))
    }

    fn spawn(&self, i: usize) -> Option<Site> {
        if i < 3 || !self.matches(i - 3, &["$", "(", "{", "prompt", ":", "$"]) {
            return None;
        }
        let options = self.find(i + 3, 36, &[",", "options", ":", "$", "}", ")"])?;
        let value = options + 3;
        let slot = if self
            .find(i + 3, options - i - 3, &["?.", "initGen", "!==", "$"])
            .is_some()
        {
            4
        } else if options == i + 3
            && self.near(i.saturating_sub(42), 42, "uuidDenyRule")
            && self.near(value, 42, "noteHooks")
        {
            9
        } else if options == i + 3
            && self.near(i.saturating_sub(55), 55, "behindLauncher")
            && (self.near(value, 50, "@hostGone") || self.near(value, 50, "hostGone"))
        {
            10
        } else {
            return None;
        };
        Some(self.wrap(
            slot,
            value,
            value,
            format!("({BRIDGE}?.options("),
            format!(")??{})", self.at(value)),
        ))
    }

    fn cli(&self, i: usize) -> Option<Site> {
        if !self.matches(i, &["env", ":", "$", ",", "cwd", ":"]) {
            return None;
        }
        let env = self.at(i + 2);
        let (slot, model) = if i >= 10
            && self.matches(
                i - 10,
                &[
                    "@--model", ",", "$", ",", "@--tools", ",", "@", "]", ",", "{",
                ],
            )
            && self.near(i, 34, "proxyTargetHost")
        {
            (SELF_TEST, self.at(i - 8))
        } else {
            let prior = self.find(
                i.saturating_sub(76),
                76,
                &[
                    "(",
                    env,
                    ",",
                    "$",
                    ".",
                    "tagLabels",
                    ")",
                    ";",
                    "let",
                    "{",
                    "code",
                    ":",
                    "$",
                    ",",
                    "stdout",
                    ":",
                    "$",
                    ",",
                    "apiErrorStatus",
                    ":",
                    "$",
                    ",",
                    "timedOut",
                    ":",
                    "$",
                    "}",
                    "=",
                    "await",
                ],
            )?;
            let flag = self.find(
                prior + 28,
                i.checked_sub(prior + 28)?,
                &["(", "$", ",", "$", ".", "flagSettings"],
            )?;
            if !self.near(i, 25, "stdin") || !self.near(i, 25, "timeoutMs") {
                return None;
            }
            (TITLE, self.at(flag + 1))
        };
        Some(self.wrap(
            slot,
            i + 2,
            i + 2,
            format!("({BRIDGE}?.options({{env:"),
            format!(",model:{model}}})?.env??{env})"),
        ))
    }

    fn settings(&self, i: usize) -> Option<Site> {
        let (slot, at, config, target) = if i >= 14
            && self.matches(
                i - 14,
                &[
                    "let",
                    "$",
                    "=",
                    "$",
                    "(",
                    "$",
                    ",",
                    "$",
                    ")",
                    ",",
                    "$",
                    "=",
                    self.at(i - 7),
                    ".",
                    "thirdParty",
                ],
            ) {
            (6, i - 14, self.at(i - 9), self.at(i - 7))
        } else if i >= 5
            && self.matches(
                i - 5,
                &[
                    "if",
                    "(",
                    "!",
                    "$",
                    ".",
                    "thirdParty",
                    ")",
                    "return",
                    ";",
                    "let",
                    "$",
                    "=",
                    "new",
                    "Map",
                    ";",
                    "for",
                    "(",
                    "let",
                    "$",
                    "of",
                    "$",
                    ".",
                    "models",
                    "?.",
                    "list",
                ],
            )
        {
            if !self.near(i + 20, 22, "maxEffort") {
                return None;
            }
            (7, i + 4, self.at(i + 15), self.at(i - 2))
        } else {
            return None;
        };
        if slot == 6 && !self.near(i, 22, "forceLoginOrgUUID") {
            return None;
        }
        Some(self.insert(
            slot,
            at,
            format!("{config}={BRIDGE}?.settings({config},{target})??{config};"),
        ))
    }

    fn owned(&self, i: usize) -> Option<Site> {
        match self.at(i) {
            "discoveryOffReason"
                if i >= 5
                    && self.matches(
                        i - 5,
                        &[
                            "let",
                            "$",
                            "=",
                            "this",
                            ".",
                            "discoveryOffReason",
                            "(",
                            ")",
                            ";",
                        ],
                    )
                    && self.near(i + 4, 50, "discoveryEnabled")
                    && self.near(i + 4, 54, "credentialSource") =>
            {
                Some(self.insert(8, i - 5, format!("await {BRIDGE}?.discover(this.creds);")))
            }
            "sessionModelSettings"
                if i >= 2
                    && self.matches(
                        i - 2,
                        &[
                            "this",
                            ".",
                            "sessionModelSettings",
                            "=",
                            "new",
                            "$",
                            "(",
                            "{",
                        ],
                    )
                    && self.near(i + 6, 40, "inFlightStartsHasStartInFlight") =>
            {
                let pos = if self.matches(i + 6, &["...", "this", ".", "commonDeps", ","]) {
                    i + 11
                } else if self.matches(
                    i + 6,
                    &[
                        "getSession",
                        ":",
                        "(",
                        "...",
                        "$",
                        ")",
                        "=>",
                        "this",
                        ".",
                        "sessions",
                        ".",
                        "get",
                    ],
                ) {
                    i + 6
                } else {
                    return None;
                };
                Some(self.insert(11, pos, "ccaPause:id=>this.pauseSession(id),".into()))
            }
            "applyModelChange"
                if i >= 3
                    && self.matches(
                        i - 3,
                        &[
                            "await",
                            "this",
                            ".",
                            "applyModelChange",
                            "(",
                            "$",
                            ",",
                            "$",
                            ",",
                            "$",
                            "?.",
                            "codeMarker",
                        ],
                    ) =>
            {
                let prev = self.at(i + 2);
                let next = self.at(i + 4);
                let resolve = self.find(
                    i.saturating_sub(68),
                    68,
                    &[
                        next,
                        "=",
                        "this",
                        ".",
                        "resolveModel",
                        "(",
                        "$",
                        ",",
                        "@set_model",
                        ",",
                        "$",
                        ")",
                    ],
                )?;
                Some(self.insert(
                    12,
                    i - 3,
                    format!(
                        "await {BRIDGE}?.switching(this.deps,{},{prev},{next});",
                        self.at(resolve + 10)
                    ),
                ))
            }
            _ => None,
        }
    }
}

pub(super) fn candidate(source: &str) -> bool {
    source.contains("permissionModeProvisional") && source.contains("byCopyAlone")
        || source.contains("discoveryOffReason")
        || source.contains("tier_alias") && source.contains("not_anthropic")
        || source.contains("initGen") && source.contains("prompt")
        || source.contains("tagLabels")
            && source.contains("timedOut")
            && source.contains("apiErrorStatus")
        || source.contains("--model")
            && source.contains("--tools")
            && source.contains("proxyTargetHost")
        || source.contains("applyModelChange") && source.contains("set_model")
        || source.contains("sessionModelSettings")
            && source.contains("inFlightStartsHasStartInFlight")
        || source.contains("noteHooks") && source.contains("uuidDenyRule")
        || source.contains("behindLauncher")
            && source.contains("hostGone")
            && source.contains("prompt")
        || source.contains("offersAutoModel") && source.contains("models")
        || source.contains("1M context window") && source.contains("models")
        || source.contains("readFile") && source.contains("extname") && source.contains("/assets/")
        || source.contains("haiku")
            && source.contains("sonnet")
            && source.contains("opus")
            && source.contains("toLowerCase")
        || source.contains("thirdParty")
            && (source.contains("forceLoginOrgUUID") || source.contains("maxEffort"))
}

pub(super) fn sites(source: &str, script: &ParserReturn<'_>) -> Vec<Site> {
    let host = Host {
        text: source,
        tree: script,
    };
    (0..script.tokens.len())
        .filter_map(|i| match host.at(i) {
            "permissionModeProvisional" => host.defaults(i),
            "function" => host.function(i),
            "Response" => host.response(i),
            "models" => host.rows(i),
            "prompt" => host.spawn(i),
            "env" => host.cli(i),
            "thirdParty" => host.settings(i),
            "discoveryOffReason" | "sessionModelSettings" | "applyModelChange" => host.owned(i),
            _ => None,
        })
        .collect()
}

pub(super) fn patch(source: &str, sites: &[Site]) -> Option<String> {
    let mut out = source.to_owned();
    let mut boundary = out.len();
    for site in sites.iter().rev() {
        if site.after > boundary {
            return None;
        }
        let tag = |side: &str, code: &str| {
            format!(
                "/*{TAG}{}_{side}_BEGIN*/{code}/*{TAG}{}_{side}_END*/",
                site.slot, site.slot
            )
        };
        if !site.suffix.is_empty() {
            out.insert_str(site.after, &tag("B", &site.suffix))
        }
        out.insert_str(site.before, &tag("A", &site.prefix));
        boundary = site.before;
    }
    crate::syntax::script(&Allocator::default(), &out)?;
    Some(out)
}

// To remove a prior injection, prove that replaying the inferred edits yields
// precisely the existing bytes. A broken or spoofed marker cannot erase code.
pub(super) fn clean(source: &str) -> Result<String> {
    let invalid = || ClaudeError::InvalidPack("模型选择器哨兵与宿主不匹配。".into());
    let mut rest = source;
    let mut original = String::new();
    let start = format!("/*{TAG}");
    while let Some((prefix, tail)) = rest.split_once(start.as_str()) {
        let (id, tail) = tail.split_once("_BEGIN*/").ok_or_else(invalid)?;
        if id.len() > 4 {
            return Err(invalid());
        }
        let (_, tail) = tail
            .split_once(&format!("/*{TAG}{id}_END*/"))
            .ok_or_else(invalid)?;
        original.push_str(prefix);
        rest = tail;
    }
    original.push_str(rest);
    if original != source {
        let arena = Allocator::default();
        let tree = crate::syntax::script(&arena, &original).ok_or_else(invalid)?;
        let mut anchors = sites(&original, &tree);
        if !source.contains(&format!("/*{TAG}{SELF_TEST}_A_BEGIN*/")) {
            anchors.retain(|s| s.slot != SELF_TEST)
        }
        drop(tree);
        drop(arena);
        if patch(&original, &anchors).as_deref() != Some(source) {
            return Err(invalid());
        }
    }
    Ok(original)
}
