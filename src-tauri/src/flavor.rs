//! The desktop commands and the renderer receive the same build-time policy.
#[path = "../build_support/flavor_schema.rs"]
mod schema;
pub use schema::*;

impl BuildFlavor {
    pub fn embedded() -> &'static Self {
        static FLAVOR: std::sync::OnceLock<BuildFlavor> = std::sync::OnceLock::new();
        FLAVOR.get_or_init(|| {
            serde_json::from_slice(include_bytes!(concat!(
                env!("OUT_DIR"),
                "/connection-flavor.json"
            )))
            .expect("invalid build-generated connection policy")
        })
    }

    pub fn endpoint_policy(&self) -> workbench::EndpointPolicy {
        workbench::EndpointPolicy {
            allow_custom_endpoints: self.allow_custom_endpoints,
            allowed_hosts: self.allowed_endpoint_hosts.iter().cloned().collect(),
            codex_provider_name: self
                .client_portal
                .as_ref()
                .filter(|portal| portal.clients.codex)
                .map(|portal| portal.display_name.clone()),
        }
    }
}
