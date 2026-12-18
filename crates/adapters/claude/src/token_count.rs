// SPDX-License-Identifier: AGPL-3.0-only
//! Format raw token counts at Claude's display sites. The shared Intl
//! implementation also formats money, views and character counts.

use super::JsLiteralPatchStats;

pub(super) const FORMATTER: &str = include_str!("token_count.js");
const SHARED: &str = "from\"./shared-35-0YRv_4Qx.js\"";

// 19.9903.1: Ln is the compact token preset, also imported under the
// alias Zd. Only match reviewed expressions in their original chunk.
fn calls(path: &str) -> &'static [&'static str] {
    let Some(name) = path.strip_prefix("assets/v1/") else {
        return &[];
    };
    match name {
        "c47fdf9b6-BJxX-yDP.js" | "c2d611398-Bg6CB8YB.js" => &["e.formatNumber(t,Ln)"],
        "ce96f5751-B9wL0PJY.js" => &["d.formatNumber(e,Ln)"],
        "cf6507c5a-CQsq5ZkK.js" => &["n.formatNumber(t,Ln)"],
        "c1c1ec7b9-DhOQz-co.js" => &["n.formatNumber(i,Ln)"],
        "c20c585fd-eIS4F713.js" => &[
            "r.formatNumber(t.tokens,Zd)",
            "i.formatNumber(t.tokens,Zd)",
            "l.formatNumber(t.usage.totalTokens,Zd)",
            "n.formatNumber(t.tokens,Zd)",
        ],
        "c21f11e6d-D2qBhIAP.js" => &["i.formatNumber(Math.round(s/1e3)*1e3,Ln)"],
        "c2bdfc627-Dqiiwegn.js" => &["r.formatNumber(e,{...Ln,maximumFractionDigits:2})"],
        "c3fef5c6f-p_ELDI_f.js" => &["e.formatNumber(t,Ln)", "e.formatNumber(n,Ln)"],
        "c44e31986-Dp60Qqn_.js" => &[
            "e.formatNumber(t,Ln)",
            "i.formatNumber(n.totalTokens,Ln)",
            "o.formatNumber(a,Ln)",
        ],
        "c57eefbba-8PvdUFJp.js" => &[
            "e.formatNumber(t.unlistedTokens,Zd)",
            "f.formatNumber(t.totals.totalTokens,Zd)",
        ],
        "c71860c77-CcmrUEUG.js" => &["e.formatNumber(t,Ln)"],
        "c87a1fcb3-BbAT85l3.js" => &["r.formatNumber(g.projectedTokens,Ln)"],
        "cd001f17c-_AdAAhFT.js" => &[
            "u.formatNumber(n.input+n.cacheRead+n.cacheWrite,Ln)",
            "u.formatNumber(n.output,Ln)",
        ],
        "cda1cd14c-8aunk3o7.js" => &["r.formatNumber(t.totalTokens,Zd)", "i.formatNumber(e,Zd)"],
        "cf74bc599-C3WQIzJG.js" => &[
            "l.formatNumber(y,Ln)",
            "l.formatNumber(1e6,Ln)",
            "l.formatNumber(S??0,Ln)",
        ],
        "cfad05426-CNFbpFcu.js" => &["e.formatNumber(t,Ln)", "e.formatNumber(t-n,Ln)"],
        "cfb4f4d74-Detiqjrn.js" => &[
            "e.formatNumber(t.tokens,Zd)",
            "d.formatNumber(g,Zd)",
            "d.formatNumber(e,Zd)",
            "d.formatNumber(a,Zd)",
            "i.formatNumber(s,Zd)",
            "i.formatNumber(u,Zd)",
        ],
        _ => &[],
    }
}

pub(super) fn retain(path: &str) -> bool {
    path.strip_prefix("ion-dist.asar/")
        .is_some_and(|p| !calls(p).is_empty())
}

pub(super) fn patch(path: &str, source: &str, stats: &mut JsLiteralPatchStats) -> Option<String> {
    let patterns = calls(path);
    if patterns.is_empty() || !source.contains(SHARED) {
        return None;
    }
    if source.contains("ccaClaudeTokenCount") {
        stats.already_localized_count += 1;
        return None;
    }
    if !patterns.iter().all(|p| source.contains(p)) {
        return None;
    }
    let mut body = source.to_owned();
    for call in patterns {
        let value = call.split_once('(')?.1.split_once(',')?.0;
        stats.replaced_count += body.matches(call).count();
        body = body.replace(call, &format!("ccaClaudeTokenCount({value})"));
    }
    body.push('\n');
    body.push_str(FORMATTER);
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reviewed_token_calls_change_and_reapplying_has_no_effect() {
        let path = "assets/v1/c47fdf9b6-BJxX-yDP.js";
        let sample = r#"import{Ln}from"./shared-35-0YRv_4Qx.js";function format(e,t){return [e.formatNumber(t,Ln),e.formatNumber(t,{style:"percent"}),e.formatNumber(t,{notation:"compact"})]}"#;
        let mut stats = JsLiteralPatchStats::default();
        assert!(patch("assets/v1/views.js", sample, &mut stats).is_none());
        assert!(patch(path, &sample.replace("shared-35", "other"), &mut stats).is_none());
        let output = patch(path, sample, &mut stats).unwrap();
        assert!(output.contains(r#"[ccaClaudeTokenCount(t),e.formatNumber(t,{style:"percent"}),e.formatNumber(t,{notation:"compact"})]"#));
        assert!(patch(path, &output, &mut stats).is_none());
        assert_eq!(stats.replaced_count, 1);
        assert_eq!(stats.already_localized_count, 1);
    }
}
