//! Spec-accurate, zero-dependency JavaScript lexer shared by Layer-3 client adapters
//! (Codex, Claude, Antigravity) to eliminate duplicated byte-level heuristics.
//!
//! Handles comments (`//`, `/* */`), string literals, nested template literals (`${...}`),
//! regex literals vs. division `/` (including control-statement headers `if (...) /re/`
//! and block vs. object braces `{ ... }`), identifiers, numbers, multi-character punctuators,
//! newline tracking (for ASI), and O(1) matched delimiter indices (`match_idx`).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsTokKind {
    Ident,
    Number,
    String,
    TemplateNoSub,
    TemplateHead,
    TemplateMid,
    TemplateTail,
    Regex,
    Punct,
}

#[derive(Debug, Clone)]
pub struct JsTok {
    pub kind: JsTokKind,
    pub start: usize,
    pub end: usize,
    /// For `(`, `[`, `{` -> index of matching `)`, `]`, `}`, and vice versa.
    pub match_idx: Option<usize>,
    /// True for `(` / `)` belonging to `if (...)`, `while (...)`, `for (...)`, `with (...)`.
    pub is_control_paren: bool,
    /// True for `{` / `}` representing a statement/function/class block rather than an object literal.
    pub is_block_brace: bool,
    /// True for tokens nested inside a template literal `${...}` interpolation expression.
    pub in_template_expr: bool,
    /// True if at least one `\n` or `\r` occurred between the previous token and this token.
    pub preceded_by_newline: bool,
    /// True for closed string/template literals; false for unterminated literals.
    pub closed: bool,
    /// True for postfix `++` / `--` operators (where a following `/` is division, not regex).
    pub is_postfix_update: bool,
}

impl JsTok {
    #[inline]
    pub fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.start..self.end]
    }
}

pub fn is_ident_start_char(c: char) -> bool {
    c == '_' || c == '$' || c.is_alphabetic()
}

pub fn is_ident_continue_char(c: char) -> bool {
    c == '_' || c == '$' || c.is_alphanumeric()
}

pub fn is_expr_prefix_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "return"
            | "case"
            | "throw"
            | "in"
            | "of"
            | "typeof"
            | "void"
            | "delete"
            | "new"
            | "instanceof"
            | "await"
            | "yield"
            | "else"
            | "do"
    )
}

fn token_is_after_member_dot(tokens: &[JsTok], source: &str, idx: usize) -> bool {
    idx > 0
        && tokens[idx - 1].kind == JsTokKind::Punct
        && matches!(tokens[idx - 1].text(source), "." | "?.")
}

fn prev_allows_regex(tokens: &[JsTok], source: &str) -> bool {
    let Some(last) = tokens.last() else {
        return true;
    };
    let last_idx = tokens.len() - 1;
    match last.kind {
        JsTokKind::Number
        | JsTokKind::String
        | JsTokKind::TemplateNoSub
        | JsTokKind::TemplateTail
        | JsTokKind::Regex => false,
        JsTokKind::TemplateHead | JsTokKind::TemplateMid => true,
        JsTokKind::Ident => {
            if token_is_after_member_dot(tokens, source, last_idx) {
                return false;
            }
            matches!(
                last.text(source),
                "return"
                    | "case"
                    | "throw"
                    | "in"
                    | "of"
                    | "typeof"
                    | "void"
                    | "delete"
                    | "new"
                    | "instanceof"
                    | "yield"
                    | "await"
                    | "else"
                    | "do"
                    | "export"
                    | "default"
            )
        }
        JsTokKind::Punct => match last.text(source) {
            ")" => last.is_control_paren,
            "}" => last.is_block_brace,
            "]" => false,
            "++" | "--" => !last.is_postfix_update,
            _ => true,
        },
    }
}

fn prev_is_expr_value_end(tokens: &[JsTok], source: &str) -> bool {
    let Some(last) = tokens.last() else {
        return false;
    };
    let last_idx = tokens.len() - 1;
    match last.kind {
        JsTokKind::Number
        | JsTokKind::String
        | JsTokKind::TemplateNoSub
        | JsTokKind::TemplateTail
        | JsTokKind::Regex => true,
        JsTokKind::Ident => {
            token_is_after_member_dot(tokens, source, last_idx)
                || !is_expr_prefix_keyword(last.text(source))
        }
        JsTokKind::Punct => match last.text(source) {
            ")" => !last.is_control_paren,
            "]" => true,
            "}" => !last.is_block_brace,
            _ => false,
        },
        JsTokKind::TemplateHead | JsTokKind::TemplateMid => false,
    }
}

fn classify_open_brace_is_block(
    tokens: &[JsTok],
    source: &str,
    open_delims: &[(u8, usize)],
) -> bool {
    let Some(last) = tokens.last() else {
        return true;
    };
    let last_idx = tokens.len() - 1;
    match last.kind {
        JsTokKind::Punct => match last.text(source) {
            ";" | "=>" => true,
            ")" => true,
            "}" => true,
            "{" => last.is_block_brace,
            ":" => {
                // Inside an object literal (`{ key: { ... } }`), `(` or `[`, a `{` after `:`
                // is always an object literal (property value or ternary branch).
                if let Some(&(delim, idx)) = open_delims.last() {
                    if delim == b'('
                        || delim == b'['
                        || (delim == b'{' && !tokens[idx].is_block_brace)
                    {
                        return false;
                    }
                }
                // Inside a block or top-level: check whether an unmatched `?` or `=` precedes `:`
                // at this same delimiter depth (ternary branch vs `case x:` / `default:` / label).
                let scope_start = open_delims.last().map(|&(_, idx)| idx + 1).unwrap_or(0);
                let mut k = last_idx;
                while k > scope_start {
                    k -= 1;
                    let t = &tokens[k];
                    if matches!(t.kind, JsTokKind::Punct) {
                        if let Some(open) = t.match_idx {
                            if open < k {
                                k = open;
                                continue;
                            }
                        }
                        match t.text(source) {
                            "?" => return false,
                            ";" => break,
                            _ => {}
                        }
                    } else if t.kind == JsTokKind::Ident
                        && matches!(t.text(source), "case" | "default")
                    {
                        return true;
                    }
                }
                // Statement label `lbl: { ... }` at block start -> block.
                if last_idx == scope_start + 1 && tokens[scope_start].kind == JsTokKind::Ident {
                    return true;
                }
                if last_idx >= 2
                    && tokens[last_idx - 1].kind == JsTokKind::Ident
                    && tokens[last_idx - 2].kind == JsTokKind::Punct
                    && matches!(tokens[last_idx - 2].text(source), ";" | "{" | "}")
                {
                    return true;
                }
                false
            }
            _ => false,
        },
        JsTokKind::Ident => {
            if token_is_after_member_dot(tokens, source, last_idx) {
                // e.g. `class A extends ns.Base {`
                return true;
            }
            match last.text(source) {
                "return" | "throw" | "yield" | "await" | "case" | "in" | "of" | "typeof"
                | "void" | "delete" | "new" | "instanceof" | "const" | "let" | "var"
                | "default" => false,
                _ => true,
            }
        }
        _ => false,
    }
}

/// Tokenize JavaScript source into a complete, delimiter-matched token stream.
pub fn tokenize_js(source: &str) -> Vec<JsTok> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut tokens: Vec<JsTok> = Vec::with_capacity((len / 4).max(16));
    let mut open_delims: Vec<(u8, usize)> = Vec::with_capacity(32);
    let mut template_brace_stack: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    let mut saw_newline = false;

    while i < len {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            while i < len && bytes[i].is_ascii_whitespace() {
                if bytes[i] == b'\n' || bytes[i] == b'\r' {
                    saw_newline = true;
                }
                i += 1;
            }
            continue;
        }

        // Line comment `//...`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }

        // Block comment `/*...*/`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' || bytes[i] == b'\r' {
                    saw_newline = true;
                }
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }

        let in_template_expr = !template_brace_stack.is_empty();
        let preceded_by_newline = saw_newline;
        saw_newline = false;

        // Closing `}` of a template literal `${...}` interpolation
        if b == b'}' && template_brace_stack.last().map(|&(d, _)| d) == Some(open_delims.len()) {
            let start = i;
            i += 1;
            let mut closed_tail = false;
            let mut next_mid = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if c == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                    i += 2;
                    next_mid = true;
                    break;
                }
                if c == b'`' {
                    i += 1;
                    closed_tail = true;
                    break;
                }
                i += 1;
            }
            if next_mid {
                tokens.push(JsTok {
                    kind: JsTokKind::TemplateMid,
                    start,
                    end: i,
                    match_idx: None,
                    is_control_paren: false,
                    is_block_brace: false,
                    in_template_expr: true,
                    preceded_by_newline,
                    closed: true,
                    is_postfix_update: false,
                });
            } else {
                let (_, head_idx) = template_brace_stack.pop().unwrap();
                let tail_idx = tokens.len();
                tokens[head_idx].match_idx = Some(tail_idx);
                tokens.push(JsTok {
                    kind: JsTokKind::TemplateTail,
                    start,
                    end: i,
                    match_idx: Some(head_idx),
                    is_control_paren: false,
                    is_block_brace: false,
                    in_template_expr: !template_brace_stack.is_empty(),
                    preceded_by_newline,
                    closed: closed_tail,
                    is_postfix_update: false,
                });
            }
            continue;
        }

        // Regex literal when `/` appears in expression-start position
        if b == b'/' && prev_allows_regex(&tokens, source) {
            let start = i;
            let mut j = i + 1;
            let mut in_class = false;
            let mut closed = false;
            while j < len {
                let c = bytes[j];
                if c == b'\\' && j + 1 < len {
                    if bytes[j + 1] == b'\n' || bytes[j + 1] == b'\r' {
                        break;
                    }
                    j += 2;
                    continue;
                }
                if c == b'\n' || c == b'\r' {
                    break;
                }
                if c == b'[' {
                    in_class = true;
                } else if c == b']' {
                    in_class = false;
                } else if c == b'/' && !in_class {
                    j += 1;
                    while j < len && bytes[j].is_ascii_alphabetic() {
                        j += 1;
                    }
                    closed = true;
                    break;
                }
                j += 1;
            }
            if closed {
                tokens.push(JsTok {
                    kind: JsTokKind::Regex,
                    start,
                    end: j,
                    match_idx: None,
                    is_control_paren: false,
                    is_block_brace: false,
                    in_template_expr,
                    preceded_by_newline,
                    closed: true,
                    is_postfix_update: false,
                });
                i = j;
                continue;
            }
        }

        // Single- or double-quoted string literal
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start = i;
            i += 1;
            let mut closed = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if c == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                if c == b'\n' || c == b'\r' {
                    break;
                }
                i += 1;
            }
            tokens.push(JsTok {
                kind: JsTokKind::String,
                start,
                end: i,
                match_idx: None,
                is_control_paren: false,
                is_block_brace: false,
                in_template_expr,
                preceded_by_newline,
                closed,
                is_postfix_update: false,
            });
            continue;
        }

        // Template literal `` `...` `` or `` `...${ ``
        if b == b'`' {
            let start = i;
            i += 1;
            let mut is_head = false;
            let mut closed = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if c == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                    i += 2;
                    is_head = true;
                    closed = true;
                    break;
                }
                if c == b'`' {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if is_head {
                let head_idx = tokens.len();
                template_brace_stack.push((open_delims.len(), head_idx));
                tokens.push(JsTok {
                    kind: JsTokKind::TemplateHead,
                    start,
                    end: i,
                    match_idx: None,
                    is_control_paren: false,
                    is_block_brace: false,
                    in_template_expr,
                    preceded_by_newline,
                    closed: true,
                    is_postfix_update: false,
                });
            } else {
                tokens.push(JsTok {
                    kind: JsTokKind::TemplateNoSub,
                    start,
                    end: i,
                    match_idx: None,
                    is_control_paren: false,
                    is_block_brace: false,
                    in_template_expr,
                    preceded_by_newline,
                    closed,
                    is_postfix_update: false,
                });
            }
            continue;
        }

        // Number literal (`42`, `0xff`, `.5`, `1.5e-3`, `1_000n`)
        if b.is_ascii_digit() || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            if b == b'0'
                && i + 1 < len
                && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
            {
                i += 2;
                while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
            } else {
                if b == b'.' {
                    i += 1;
                }
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if b != b'.'
                    && i < len
                    && bytes[i] == b'.'
                    && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
                {
                    i += 1;
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
                    let save = i;
                    i += 1;
                    if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
                        i += 1;
                    }
                    if i < len && bytes[i].is_ascii_digit() {
                        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    } else {
                        i = save;
                    }
                }
            }
            if i < len && bytes[i] == b'n' {
                i += 1;
            }
            tokens.push(JsTok {
                kind: JsTokKind::Number,
                start,
                end: i,
                match_idx: None,
                is_control_paren: false,
                is_block_brace: false,
                in_template_expr,
                preceded_by_newline,
                closed: true,
                is_postfix_update: false,
            });
            continue;
        }

        // Identifier / keyword (ASCII fast-path + Unicode letters)
        let ch = source[i..].chars().next().unwrap();
        if is_ident_start_char(ch) {
            let start = i;
            i += ch.len_utf8();
            while i < len {
                let nb = bytes[i];
                if nb.is_ascii() {
                    if nb.is_ascii_alphanumeric() || nb == b'_' || nb == b'$' {
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    let nc = source[i..].chars().next().unwrap();
                    if is_ident_continue_char(nc) {
                        i += nc.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            tokens.push(JsTok {
                kind: JsTokKind::Ident,
                start,
                end: i,
                match_idx: None,
                is_control_paren: false,
                is_block_brace: false,
                in_template_expr,
                preceded_by_newline,
                closed: true,
                is_postfix_update: false,
            });
            continue;
        }

        // Multi-character punctuators
        let start = i;
        let rem = &bytes[i..];
        let punct_len = if rem.len() >= 4 && rem.starts_with(b">>>=") {
            4
        } else if rem.len() >= 3
            && (rem.starts_with(b"...")
                || rem.starts_with(b"===")
                || rem.starts_with(b"!==")
                || rem.starts_with(b">>>")
                || rem.starts_with(b"??=")
                || rem.starts_with(b"||=")
                || rem.starts_with(b"&&=")
                || rem.starts_with(b"**=")
                || rem.starts_with(b"<<=")
                || rem.starts_with(b">>="))
        {
            3
        } else if rem.len() >= 2
            && ((rem[0] == b'?' && rem[1] == b'.' && !rem.get(2).is_some_and(u8::is_ascii_digit))
                || rem.starts_with(b"==")
                || rem.starts_with(b"!=")
                || rem.starts_with(b"<=")
                || rem.starts_with(b">=")
                || rem.starts_with(b"=>")
                || rem.starts_with(b"&&")
                || rem.starts_with(b"||")
                || rem.starts_with(b"??")
                || rem.starts_with(b"++")
                || rem.starts_with(b"--")
                || rem.starts_with(b"**")
                || rem.starts_with(b"<<")
                || rem.starts_with(b">>")
                || rem.starts_with(b"+=")
                || rem.starts_with(b"-=")
                || rem.starts_with(b"*=")
                || rem.starts_with(b"/=")
                || rem.starts_with(b"%=")
                || rem.starts_with(b"&=")
                || rem.starts_with(b"|=")
                || rem.starts_with(b"^="))
        {
            2
        } else {
            ch.len_utf8()
        };
        i += punct_len;

        let tok_idx = tokens.len();
        let mut is_control_paren = false;
        let mut is_block_brace = false;
        let mut match_idx = None;
        let mut is_postfix_update = false;

        if punct_len == 2 && (rem.starts_with(b"++") || rem.starts_with(b"--")) {
            is_postfix_update = !preceded_by_newline && prev_is_expr_value_end(&tokens, source);
        }

        if punct_len == 1 {
            match b {
                b'(' => {
                    is_control_paren = tokens.last().is_some_and(|prev| {
                        prev.kind == JsTokKind::Ident
                            && !token_is_after_member_dot(&tokens, source, tokens.len() - 1)
                            && matches!(prev.text(source), "if" | "while" | "for" | "with")
                    });
                    open_delims.push((b'(', tok_idx));
                }
                b'[' => {
                    open_delims.push((b'[', tok_idx));
                }
                b'{' => {
                    is_block_brace = classify_open_brace_is_block(&tokens, source, &open_delims);
                    open_delims.push((b'{', tok_idx));
                }
                b')' | b']' | b'}' => {
                    let expected_open = match b {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    if let Some(pos) = open_delims.iter().rposition(|&(d, _)| d == expected_open) {
                        let (_, open_idx) = open_delims[pos];
                        open_delims.truncate(pos);
                        tokens[open_idx].match_idx = Some(tok_idx);
                        match_idx = Some(open_idx);
                        is_control_paren = tokens[open_idx].is_control_paren;
                        is_block_brace = tokens[open_idx].is_block_brace;
                    }
                }
                _ => {}
            }
        }

        tokens.push(JsTok {
            kind: JsTokKind::Punct,
            start,
            end: i,
            match_idx,
            is_control_paren,
            is_block_brace,
            in_template_expr,
            preceded_by_newline,
            closed: true,
            is_postfix_update,
        });
    }

    tokens
}

/// Decode a JS string literal (without outer quotes) if it contains only simple escapes.
pub fn decode_simple_js_string(raw_inner: &str) -> Option<String> {
    let mut out = String::with_capacity(raw_inner.len());
    let mut chars = raw_inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                '`' => out.push('`'),
                _ => return None,
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// Decode a closed `String` or `TemplateNoSub` token to its string value.
pub fn decode_js_string_token(tok: &JsTok, source: &str) -> Option<String> {
    if !tok.closed || !matches!(tok.kind, JsTokKind::String | JsTokKind::TemplateNoSub) {
        return None;
    }
    let raw = tok.text(source);
    if raw.len() < 2 {
        return None;
    }
    decode_simple_js_string(&raw[1..raw.len() - 1])
}

/// Encode a replacement string using the original quote character (`'`, `"`, or `` ` ``).
pub fn encode_js_string(value: &str, quote: char) -> Option<String> {
    if value.contains('\n') || value.contains('\r') || value.contains('\0') {
        return None;
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    for ch in value.chars() {
        if ch == '\\' || ch == quote {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push(quote);
    Some(out)
}
