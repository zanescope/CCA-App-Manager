use connections::{vault::SystemVault, ConnectionEngine, ConnectionError, EndpointPolicy, Slot};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::{c_char, c_int, c_void},
    path::PathBuf,
    ptr,
};
use tx_engine::SharedStateRoot;
use workbench::audit_store::AuditStore;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    home: PathBuf,
    flavor: String,
    allow_custom_endpoints: bool,
    allowed_hosts: BTreeSet<String>,
    codex_provider_name: Option<String>,
    operation: Operation,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Operation {
    Status,
    Preview {
        to: Slot,
    },
    Prepare {
        to: Slot,
        confirmation: String,
    },
    Recover {
        transaction: Option<String>,
    },
    HistorySummary,
    SyncHistory,
    SyncThread {
        #[serde(rename = "threadId")]
        thread_id: String,
        to: Slot,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Response<T> {
    Ok { value: T },
    Err { error: &'static str },
}

fn json<T: Serialize>(result: Result<T, ConnectionError>) -> Option<Zeroizing<String>> {
    let response = match result {
        Ok(value) => Response::Ok { value },
        Err(error) => Response::Err {
            error: match error {
                ConnectionError::Pending => "pending",
                ConnectionError::Conflict => "conflict",
                ConnectionError::Endpoint => "endpoint",
                ConnectionError::Busy => "busy",
                _ => "unavailable",
            },
        },
    };
    serde_json::to_string(&response).ok().map(Zeroizing::new)
}

fn exchange(input: &[u8]) -> Option<Zeroizing<String>> {
    if let Ok(command) = serde_json::from_slice::<crate::portal::Command>(input) {
        return Some(Zeroizing::new(crate::portal::execute(command).to_string()));
    }
    let request: Request = serde_json::from_slice(input).ok()?;
    if !request.home.is_absolute() || tx_engine::validate_id(&request.flavor).is_err() {
        return None;
    }
    let shared = SharedStateRoot::default_persistent().ok()?;
    let audit = AuditStore::open(AuditStore::default_log_path().ok()?);
    let endpoints = EndpointPolicy {
        allow_custom_endpoints: request.allow_custom_endpoints,
        allowed_hosts: request.allowed_hosts,
        codex_provider_name: request.codex_provider_name,
    };
    let engine = ConnectionEngine {
        shared: &shared,
        vault: &SystemVault,
        audit: &audit,
        flavor: &request.flavor,
        endpoints: &endpoints,
    };
    let home = &request.home;
    match request.operation {
        Operation::Status => json(engine.codex_portal_status(home)),
        Operation::Preview { to } => json(engine.preview_codex_live(home, to)),
        Operation::Prepare { to, confirmation } => {
            json(engine.prepare_codex_live(home, to, &confirmation))
        }
        Operation::Recover { transaction } => {
            json(engine.recover_codex_live(home, transaction.as_deref()))
        }
        Operation::HistorySummary => json(engine.codex_history_summary(home)),
        Operation::SyncHistory => json(engine.sync_codex_history(home)),
        Operation::SyncThread { thread_id, to } => {
            json(engine.sync_codex_thread(home, &thread_id, to))
        }
    }
}

type Handle = *mut c_void;
type Callback = unsafe extern "C" fn(Handle, Handle) -> Handle;
const NAPI_OK: c_int = 0;
const MAX_REQUEST_BYTES: usize = 32 * 1024;

// Electron exports Node-API from the host executable or chrome.dll depending
// on its build. Resolve the already-loaded module without a DLL search.
macro_rules! node_exports {
    ($(fn $name:ident($($arg:ident: $typ:ty),* $(,)?) -> c_int;)*) => {$(
        unsafe fn $name($($arg: $typ),*) -> c_int {
            use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
            type Api = unsafe extern "C" fn($($typ),*) -> c_int;
            static FUNCTION: std::sync::OnceLock<Api> = std::sync::OnceLock::new();
            if let Some(call)=FUNCTION.get() {return unsafe {call($($arg),*)};}
            let symbol = concat!(stringify!($name), "\0");
            for module in [ptr::null(), windows_sys::w!("chrome.dll"), windows_sys::w!("node.dll")] {
                let host = unsafe { GetModuleHandleW(module) };
                if host.is_null() {continue;}
                if let Some(address) = unsafe { GetProcAddress(host, symbol.as_ptr()) } {
                    let call: unsafe extern "C" fn($($typ),*) -> c_int = unsafe { std::mem::transmute(address) };
                    let _=FUNCTION.set(call);
                    return unsafe { call($($arg),*) };
                }
            }
            -1
        }
    )*}
}
node_exports! {
    fn napi_get_cb_info(
        env: Handle,
        info: Handle,
        argc: *mut usize,
        argv: *mut Handle,
        this_arg: *mut Handle,
        data: *mut *mut c_void,
    ) -> c_int;
    fn napi_get_value_string_utf8(
        env: Handle,
        value: Handle,
        buffer: *mut c_char,
        size: usize,
        length: *mut usize,
    ) -> c_int;
    fn napi_create_string_utf8(
        env: Handle,
        value: *const c_char,
        length: usize,
        result: *mut Handle,
    ) -> c_int;
    fn napi_create_function(
        env: Handle,
        name: *const c_char,
        length: usize,
        callback: Callback,
        data: *mut c_void,
        result: *mut Handle,
    ) -> c_int;
    fn napi_set_named_property(
        env: Handle,
        object: Handle,
        name: *const c_char,
        value: Handle,
    ) -> c_int;
}

unsafe fn read_request(env: Handle, info: Handle) -> Option<Zeroizing<Vec<u8>>> {
    let mut count = 1;
    let mut value = ptr::null_mut();
    let mut bytes = 0;
    // Node owns the handles. Each output points to initialized writable storage.
    if unsafe {
        napi_get_cb_info(
            env,
            info,
            &mut count,
            &mut value,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    } != NAPI_OK
        || count != 1
        || unsafe { napi_get_value_string_utf8(env, value, ptr::null_mut(), 0, &mut bytes) }
            != NAPI_OK
        || bytes > MAX_REQUEST_BYTES
    {
        return None;
    }
    let mut input = Zeroizing::new(vec![0u8; bytes + 1]);
    if unsafe {
        napi_get_value_string_utf8(
            env,
            value,
            input.as_mut_ptr().cast(),
            input.len(),
            &mut bytes,
        )
    } != NAPI_OK
    {
        return None;
    }
    input.truncate(bytes);
    Some(input)
}

unsafe extern "C" fn handle_request(env: Handle, info: Handle) -> Handle {
    let result = std::panic::catch_unwind(|| {
        let input = unsafe { read_request(env, info) }?;
        exchange(&input)
    })
    .ok()
    .flatten();
    let json = result
        .as_deref()
        .map(String::as_str)
        .unwrap_or(r#"{"error":"unavailable"}"#);
    let mut value = ptr::null_mut();
    // Node copies exactly this UTF-8 range before the Rust allocation is dropped.
    if unsafe { napi_create_string_utf8(env, json.as_ptr().cast(), json.len(), &mut value) }
        == NAPI_OK
    {
        value
    } else {
        ptr::null_mut()
    }
}

unsafe extern "C" fn read_credential(env: Handle, info: Handle) -> Handle {
    let result = std::panic::catch_unwind(|| {
        let input = unsafe { read_request(env, info) }?;
        let route: connections::vault::GatewayCredential = serde_json::from_slice(&input).ok()?;
        let flavor = crate::portal::antigravity_credential_flavor()?;
        route.read(flavor).ok()
    })
    .ok()
    .flatten();
    let key = result
        .as_ref()
        .map_or(&[][..], connections::SecretBytes::as_slice);
    let mut value = ptr::null_mut();
    // The JS engine copies the UTF-8 bytes. The native allocation is zeroized on return.
    if unsafe { napi_create_string_utf8(env, key.as_ptr().cast(), key.len(), &mut value) }
        == NAPI_OK
    {
        value
    } else {
        ptr::null_mut()
    }
}

#[no_mangle]
extern "C" fn node_api_module_get_api_version_v1() -> c_int {
    8
}

#[no_mangle]
unsafe extern "C" fn napi_register_module_v1(env: Handle, exports: Handle) -> Handle {
    for (name, callback) in [
        (c"exchange", handle_request as Callback),
        (c"readCredential", read_credential as Callback),
    ] {
        let mut function = ptr::null_mut();
        // The loader supplies a live environment and exports object.
        if unsafe {
            napi_create_function(
                env,
                name.as_ptr(),
                name.count_bytes(),
                callback,
                ptr::null_mut(),
                &mut function,
            )
        } != NAPI_OK
            || unsafe { napi_set_named_property(env, exports, name.as_ptr(), function) } != NAPI_OK
        {
            return ptr::null_mut();
        }
    }
    exports
}
