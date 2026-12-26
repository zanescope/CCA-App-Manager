use core_foundation::{
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    data::CFData,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use std::ptr;

use super::{bank::NativeEntries, ConnectionError, SecretBytes};

#[link(name = "Security", kind = "framework")]
extern "C" {
    #[link_name = "kSecClass"]
    static CLASS: CFStringRef;
    #[link_name = "kSecClassGenericPassword"]
    static GENERIC_PASSWORD: CFStringRef;
    #[link_name = "kSecAttrService"]
    static SERVICE: CFStringRef;
    #[link_name = "kSecAttrAccount"]
    static ACCOUNT: CFStringRef;
    #[link_name = "kSecUseAuthenticationUI"]
    static AUTH_UI: CFStringRef;
    #[link_name = "kSecUseAuthenticationUIFail"]
    static AUTH_FAIL: CFStringRef;
    #[link_name = "kSecReturnData"]
    static RETURN_DATA: CFStringRef;
    #[link_name = "kSecValueData"]
    static VALUE_DATA: CFStringRef;
    #[link_name = "SecItemCopyMatching"]
    fn copy_matching(query: CFDictionaryRef, result: *mut CFTypeRef) -> i32;
    #[link_name = "SecItemAdd"]
    fn add(attributes: CFDictionaryRef, result: *mut CFTypeRef) -> i32;
    #[link_name = "SecItemUpdate"]
    fn update(query: CFDictionaryRef, attributes: CFDictionaryRef) -> i32;
    #[link_name = "SecItemDelete"]
    fn delete(query: CFDictionaryRef) -> i32;
}

const ITEM_NOT_FOUND: i32 = -25300;

pub(super) struct NativeStore;

fn failure(status: i32) -> ConnectionError {
    ConnectionError::Vault(format!("macOS Keychain returned {status}"))
}

// All symbol arguments are immutable Core Foundation strings exported by Security.framework.
fn symbol(raw: CFStringRef) -> CFString {
    unsafe { CFString::wrap_under_get_rule(raw) }
}

fn query(key: &str) -> Vec<(CFString, CFType)> {
    unsafe {
        vec![
            (symbol(CLASS), symbol(GENERIC_PASSWORD).as_CFType()),
            // Keychain queries under the bank lock must never wait for a prompt.
            (symbol(AUTH_UI), symbol(AUTH_FAIL).as_CFType()),
            (
                symbol(SERVICE),
                CFString::new("org.cca-app-manager.connections").as_CFType(),
            ),
            (symbol(ACCOUNT), CFString::new(key).as_CFType()),
        ]
    }
}

impl NativeEntries for NativeStore {
    fn read(&self, key: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        let mut fields = query(key);
        fields.push((
            symbol(unsafe { RETURN_DATA }),
            CFBoolean::true_value().as_CFType(),
        ));
        let query = CFDictionary::from_CFType_pairs(&fields);
        let mut raw: CFTypeRef = ptr::null();
        let status = unsafe { copy_matching(query.as_concrete_TypeRef(), &mut raw) };
        if status == ITEM_NOT_FOUND {
            return Ok(None);
        }
        if status != 0 {
            return Err(failure(status));
        }
        if raw.is_null() {
            return Err(ConnectionError::Vault("Keychain returned no data".into()));
        }
        // CopyMatching transfers a retained reference; downcast validates the runtime type.
        let data = unsafe { CFType::wrap_under_create_rule(raw) }
            .downcast_into::<CFData>()
            .ok_or_else(|| ConnectionError::Vault("invalid Keychain record type".into()))?;
        Ok(Some(SecretBytes::new(data.bytes().to_vec())))
    }

    fn write(&self, key: &str, bytes: &[u8]) -> Result<(), ConnectionError> {
        let mut fields = query(key);
        let filter = CFDictionary::from_CFType_pairs(&fields);
        let value = (
            symbol(unsafe { VALUE_DATA }),
            CFData::from_buffer(bytes).as_CFType(),
        );
        let attributes = CFDictionary::from_CFType_pairs(std::slice::from_ref(&value));
        let status = unsafe {
            update(
                filter.as_concrete_TypeRef(),
                attributes.as_concrete_TypeRef(),
            )
        };
        if status == 0 {
            return Ok(());
        }
        if status != ITEM_NOT_FOUND {
            return Err(failure(status));
        }
        fields.push(value);
        let attributes = CFDictionary::from_CFType_pairs(&fields);
        let status = unsafe { add(attributes.as_concrete_TypeRef(), ptr::null_mut()) };
        if status == 0 {
            Ok(())
        } else {
            Err(failure(status))
        }
    }

    fn delete(&self, key: &str) -> Result<(), ConnectionError> {
        let filter = CFDictionary::from_CFType_pairs(&query(key));
        let status = unsafe { delete(filter.as_concrete_TypeRef()) };
        if status == 0 || status == ITEM_NOT_FOUND {
            Ok(())
        } else {
            Err(failure(status))
        }
    }
}
