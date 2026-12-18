// The wire ID is independent of the stable local storage namespaces.
use std::sync::LazyLock;

pub fn default_flavor_id() -> &'static str {
    #[derive(serde::Deserialize)]
    struct Identity<'a> {
        #[serde(rename = "flavorId")]
        id: &'a str,
    }
    static ID: LazyLock<&'static str> = LazyLock::new(|| {
        serde_json::from_str::<Identity<'_>>(include_str!("policy.json"))
            .expect("invalid embedded compatibility policy")
            .id
    });
    *ID
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Channel<'a> {
    pub url: &'a str,
    pub public_key: &'a str,
    pub state_id: &'a str,
    pub cache_id: &'a str,
    pub previous_payload_sha256: Vec<&'a str>,
}

// The directory names are part of the on-disk format. Keep the same directories
// and locks across upgrades, including when a cached signature has expired.
pub fn default_channel() -> &'static Channel<'static> {
    static CHANNEL: LazyLock<Channel<'static>> = LazyLock::new(|| {
        let channel: Channel<'_> = serde_json::from_str(include_str!("default.json"))
            .expect("invalid embedded compatibility channel");
        let valid = |s: &str| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit());
        assert!(
            channel.url.starts_with("https://")
                && valid(channel.public_key)
                && valid(channel.state_id)
                && valid(channel.cache_id)
                && channel.previous_payload_sha256.iter().all(|s| valid(s))
        );
        channel
    });
    &CHANNEL
}
