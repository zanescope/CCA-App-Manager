//! Vault snapshots keep the exact UTF-8 source, including line endings and whitespace.
//! Encoding a config as JSON integers would multiply Windows Credential Manager entries.
use super::ProfileFiles;
use serde::{
    ser::{Error, SerializeMap},
    Deserialize, Deserializer, Serializer,
};
use std::collections::BTreeMap;
use zeroize::Zeroize;

pub fn serialize<S: Serializer>(files: &ProfileFiles, serializer: S) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(files.len()))?;
    for (name, value) in files {
        let text = value
            .as_deref()
            .map(std::str::from_utf8)
            .transpose()
            .map_err(S::Error::custom)?;
        map.serialize_entry(name, &text)?;
    }
    map.end()
}
pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ProfileFiles, D::Error> {
    let map = BTreeMap::<String, Option<String>>::deserialize(deserializer)?;
    Ok(map
        .into_iter()
        .map(|(k, value)| (k, value.map(String::into_bytes)))
        .collect())
}
pub fn clear(files: &mut ProfileFiles) {
    for content in files.values_mut().flatten() {
        content.zeroize();
    }
}
