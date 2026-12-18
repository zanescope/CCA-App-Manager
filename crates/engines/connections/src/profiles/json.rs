//! Shared three-way restore for JSON profiles. Preserve original bytes when
//! the restored object matches, including a file that was initially absent.
use super::{ProfileError, ProfileFiles};
use serde_json::{Map, Value};

pub(super) type Object = Map<String, Value>;
pub(super) fn object(bytes: Option<&[u8]>, path: &'static str) -> Result<Object, ProfileError> {
    bytes
        .map(|v| serde_json::from_slice(v).map_err(|_| ProfileError::Invalid(path)))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn encode(obj: &Object) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(obj).expect("serializing a JSON object into memory");
    bytes.push(b'\n');
    bytes
}

pub(super) fn set(files: &mut ProfileFiles, name: &str, obj: &Object) {
    files.insert(name.into(), Some(encode(obj)));
}

pub(super) fn merge_field(
    current: &mut Object,
    name: &str,
    old: &Object,
    applied: &Object,
    path: &'static str,
) -> Result<(), ProfileError> {
    let live = current.get(name);
    let original = old.get(name);
    if live == original {
        return Ok(());
    }
    if live != applied.get(name) {
        return Err(ProfileError::Conflict(path));
    }
    match original {
        Some(v) => {
            current.insert(name.into(), v.clone());
        }
        None => {
            current.remove(name);
        }
    }
    Ok(())
}

pub(super) fn store_restored(
    out: &mut ProfileFiles,
    path: &'static str,
    original: Option<&[u8]>,
    parsed_original: &Object,
    restored: &Object,
) {
    if restored == parsed_original {
        out.insert(path.into(), original.map(<[u8]>::to_vec));
    } else {
        set(out, path, restored);
    }
}
