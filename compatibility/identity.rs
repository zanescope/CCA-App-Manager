// This wire ID also namespaces existing credentials, settings and signed caches.
// Read it from the checked-in policy, independently of any downloaded rules.
pub fn default_flavor_id() -> &'static str {
    #[derive(serde::Deserialize)]
    struct Identity<'a> {
        #[serde(rename = "flavorId")]
        id: &'a str,
    }
    static ID: std::sync::LazyLock<&'static str> = std::sync::LazyLock::new(|| {
        serde_json::from_str::<Identity<'_>>(include_str!("policy.json"))
            .expect("invalid embedded compatibility policy")
            .id
    });
    *ID
}
