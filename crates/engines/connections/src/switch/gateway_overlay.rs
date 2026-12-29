//! A crashed Antigravity launch can leave the temporary native menu on disk.
//! Interpret the signed-in profile in memory, retaining the full raw preimage
//! for confirmation, conflict detection and replay.
use super::*;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    profile: String,
    previous: Value,
    installed: String,
    #[serde(default)]
    binding: Option<String>,
}

fn generated_menu(value: &Value) -> bool {
    let Some(models) = value.as_object() else {
        return false;
    };
    let Some(selected) = models.get("defaultModelId").and_then(Value::as_str) else {
        return false;
    };
    let Some(list) = models.get("list").and_then(Value::as_array) else {
        return false;
    };
    let mut ids = BTreeSet::new();
    models.len() == 2
        && list.iter().all(|row| {
            let Some(id) = row.get("modelId").and_then(Value::as_str) else {
                return false;
            };
            !id.is_empty()
                && ids.insert(id)
                && row["displayName"].is_string()
                && row.as_object().is_some_and(|fields| {
                    fields.iter().all(|(name, value)| match name.as_str() {
                        "modelId" | "displayName" => value.is_string(),
                        "supportsThinking" => value.is_boolean(),
                        "thinkingBudget" | "maxTokens" | "maxOutputTokens" => {
                            value.as_u64().is_some()
                        }
                        _ => false,
                    })
                })
        })
        && ids.contains(selected)
}

impl Scope {
    pub(super) fn gateway_without_startup_models(
        &self,
        current: &ProfileFiles,
        saved: &Saved,
    ) -> Result<Option<ProfileFiles>> {
        if self.client != Client::Antigravity {
            return Ok(None);
        }
        let Some(raw) = current.get("config.json").and_then(Option::as_deref) else {
            return Ok(None);
        };
        let mut config: Value = decode(raw)?;
        if config["models"].get("list").is_none() {
            return Ok(None);
        }
        let path = self.home.join("cca-ag-startup-models.json");
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            // Without an explicit receipt this is the user's own model list.
            // Never reinterpret a damaged or unreadable receipt as an absence.
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && config["models"]["list"].is_array() =>
            {
                return Ok(None)
            }
            Err(_) => return Err(Error::Conflict),
        };
        if !meta.is_file() || meta.len() > 4096 || fs_guard::is_redirect(&path, &meta)? {
            return Err(Error::Conflict);
        }
        let receipt: Receipt =
            decode(&read(&path)?.ok_or(Error::Conflict)?).map_err(|_| Error::Conflict)?;
        let applied = profiles::antigravity_portal_identity(&saved.applied)?;
        let config_path = self.home.join("config.json");
        let name = config_path.to_str().ok_or(Error::Invalid)?;
        #[cfg(windows)]
        let name = name.strip_prefix(r"\\?\").unwrap_or(name);
        // JavaScript hashes the JSON string of the recursively sorted object.
        // Arrays stay ordered, and the path hash uses the host's spelling.
        let mut menu = config["models"].clone();
        menu.sort_all_objects();
        let text = serde_json::to_string(&menu).map_err(|_| Error::Invalid)?;
        let prior = receipt.previous["defaultModelId"]
            .as_str()
            .ok_or(Error::Conflict)?;
        let retained = receipt.previous == applied["models"];
        let valid_binding = match &receipt.binding {
            None => retained,
            Some(binding) => {
                binding == &digest(&(&receipt.profile, prior, &receipt.installed))?
                    && (retained
                        || menu["list"].as_array().is_some_and(|list| {
                            list.iter().any(|row| {
                                row["modelId"].as_str().is_some_and(|id| {
                                    id == prior
                                        || id.strip_prefix(prior).is_some_and(|tail| {
                                            matches!(tail, "-low" | "-medium" | "-high" | "-xhigh")
                                        })
                                })
                            })
                        }))
            }
        };
        if !matches!(receipt.version, 1 | 2)
            || receipt.profile != digest(&name)?
            || prior.is_empty()
            || !valid_binding
            || !receipt.previous.as_object().is_some_and(|fields| {
                fields.len() == 1 && fields.get("defaultModelId").is_some_and(Value::is_string)
            })
            || !generated_menu(&menu)
            || receipt.installed != digest(&text)?
        {
            return Err(Error::Conflict);
        }
        saved.gateway_edit(current)?;
        config["models"] = receipt.previous;
        let mut restored = current.clone();
        restored.insert(
            "config.json".into(),
            Some(serde_json::to_vec_pretty(&config).map_err(|_| Error::Invalid)?),
        );
        Ok(Some(restored))
    }
}
