use std::cmp::Ordering;

// Keep numeric components within the exact range of the desktop JS client.
fn number(s: &str) -> Option<u64> {
    if !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|&n| n < (1_u64 << 53))
}

fn valid_suffix(s: &str) -> bool {
    s.split('.').all(|part| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn parse(raw: &str) -> Option<(Vec<u64>, Option<&str>)> {
    let raw = raw.trim();
    let raw = raw.strip_prefix(['v', 'V']).unwrap_or(raw);
    let release = match raw.split_once('+') {
        Some((release, build)) => valid_suffix(build).then_some(release)?,
        None => raw,
    };
    let (core, pre) = match release.split_once('-') {
        Some((core, pre)) => (core, Some(valid_suffix(pre).then_some(pre)?)),
        None => (release, None),
    };
    let mut parts = core.split('.').map(number).collect::<Option<Vec<_>>>()?;
    while parts.last() == Some(&0) {
        parts.pop();
    }
    Some((parts, pre))
}

pub(crate) fn is_dotted_version(raw: &str) -> bool {
    parse(raw).is_some()
}

/// Numeric release order, including four-part MSIX versions and prereleases.
/// Build metadata and trailing zero components do not change precedence.
pub fn compare_dotted_versions(a: &str, b: &str) -> Option<Ordering> {
    let (left, a_pre) = parse(a)?;
    let (right, b_pre) = parse(b)?;
    Some(left.cmp(&right).then_with(|| match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            // Numeric identifiers precede text. Compare arbitrary-length decimal
            // identifiers by magnitude without floating point rounding.
            fn key(part: &str) -> (bool, usize, &str) {
                if part.bytes().all(|c| c.is_ascii_digit()) {
                    let digits = part.trim_start_matches('0');
                    (false, digits.len(), digits)
                } else {
                    (true, 0, part)
                }
            }
            a.split('.').map(key).cmp(b.split('.').map(key))
        }
    }))
}

#[test]
fn client_version_order_matches_desktop() {
    let cases: Vec<(String, String, Option<i8>)> = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/client_versions.json"
    ))
    .unwrap();
    for (a, b, result) in cases {
        let order = result.map(|v| v.cmp(&0));
        assert_eq!(compare_dotted_versions(&a, &b), order, "{a} vs {b}");
        assert_eq!(
            compare_dotted_versions(&b, &a),
            order.map(Ordering::reverse)
        );
    }
}
