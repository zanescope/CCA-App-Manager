#[path = "../../../foundation/client_version.rs"]
mod client_version;
pub use client_version::compare_dotted_versions;
#[cfg(test)]
use std::cmp::Ordering;

pub fn is_stable_version(raw: &str) -> bool {
    client_version::parse(raw).is_some_and(|(_, pre)| pre.is_none())
}

pub(crate) fn is_dotted_version(raw: &str) -> bool {
    client_version::parse(raw).is_some()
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
