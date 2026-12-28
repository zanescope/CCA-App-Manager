//! Generates the frontend contract from the production command signatures and ts-rs DTOs.
use std::{collections::BTreeMap, fmt::Write, path::PathBuf};

use cca_app_manager_lib::{
    commands::StagedProviderPreview,
    connections::{
        connection_import::{CcSwitchProvider, PendingConnectionImport},
        ConnectionRequestWire,
    },
    flavor::BuildFlavor,
    portal::PortalClient,
    portal_account::{PortalAccountStatus, ProfileAmount},
};
use heck::ToLowerCamelCase;
use syn::{FnArg, GenericArgument, Item, Pat, PathArguments, ReturnType, Type};
use ts_rs::{Config, TypeVisitor, TS};
use workbench::{
    coordinator::{
        downgrade::{DowngradeSnapshot, DowngradeSnapshotPreview},
        replacement::{
            ReplacementPreview, ReplacementRequest, ReplacementStatus, ReplacementTrack,
        },
        *,
    },
    process_guard::{CloseAppProcessesReport, ProcessCheckReport},
    queries::*,
    scan::AllAppsScanReport,
    *,
};

struct Declarations {
    config: Config,
    types: BTreeMap<String, String>,
}

impl TypeVisitor for Declarations {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        if T::output_path().is_none() {
            return;
        }
        let name = T::ident(&self.config);
        let declaration = T::decl(&self.config);
        if let Some(existing) = self.types.get(&name) {
            assert_eq!(existing, &declaration, "conflicting definitions of {name}");
            return;
        }
        self.types.insert(name, declaration);
        T::visit_dependencies(self);
    }
}

pub struct Argument {
    pub name: String,
    pub ty: String,
    pub optional: bool,
}

pub struct Command {
    pub arguments: Vec<Argument>,
    pub result: String,
}

fn type_name(ty: &Type) -> (&syn::Ident, &PathArguments) {
    let Type::Path(path) = ty else {
        panic!("unsupported IPC type")
    };
    let segment = path.path.segments.last().unwrap();
    (&segment.ident, &segment.arguments)
}

fn type_argument(args: &PathArguments) -> &Type {
    let PathArguments::AngleBracketed(args) = args else {
        panic!("expected a type argument")
    };
    let Some(GenericArgument::Type(arg)) = args.args.first() else {
        panic!("expected a type argument")
    };
    assert_eq!(args.args.len(), 1);
    arg
}

fn wire_type(ty: &Type) -> String {
    if matches!(ty, Type::Tuple(tuple) if tuple.elems.is_empty()) {
        return "null".into();
    }
    let (ident, args) = type_name(ty);
    match ident.to_string().as_str() {
        "IpcResult" => wire_type(type_argument(args)),
        "Vec" => format!("Array<{}>", wire_type(type_argument(args))),
        "Option" => format!("{} | null", wire_type(type_argument(args))),
        "bool" => "boolean".into(),
        "f64" | "u64" | "u32" => "number".into(),
        "String" | "PathBuf" | "ImportApiKey" => "string".into(),
        "VerificationInput" => "VerificationSelection".into(),
        // The scanner sends the same DTO over this optional preview channel and in its final reply.
        "JavaScriptChannelId" => "Channel<AllAppsScanReport>".into(),
        name => {
            assert!(matches!(args, PathArguments::None));
            name.to_string()
        }
    }
}

pub fn commands() -> BTreeMap<String, Command> {
    let mut commands = BTreeMap::new();
    let source = syn::parse_file(include_str!("../../src/commands.rs")).unwrap();
    for item in source.items {
        let Item::Fn(f) = item else { continue };
        if !f.attrs.iter().any(|a| {
            a.path()
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .eq(["tauri", "command"])
        }) {
            continue;
        }
        let mut arguments = Vec::new();
        for arg in f.sig.inputs {
            let FnArg::Typed(arg) = arg else {
                panic!("unexpected method receiver")
            };
            let (ty, _) = type_name(&arg.ty);
            if ty == "State" || ty == "Webview" {
                continue;
            }
            let Pat::Ident(param) = *arg.pat else {
                panic!("expected a named IPC argument")
            };
            arguments.push(Argument {
                name: param.ident.to_string().to_lower_camel_case(),
                ty: if ty == "UninstallPlan" {
                    "UninstallPlanInput".into()
                } else {
                    wire_type(&arg.ty)
                },
                optional: ty == "Option",
            });
        }
        let ReturnType::Type(_, result) = f.sig.output else {
            panic!("expected an IPC response")
        };
        commands.insert(
            f.sig.ident.to_string(),
            Command {
                arguments,
                result: wire_type(&result),
            },
        );
    }
    commands
}

// UninstallPlan is both a serialized preview and an input. Legacy previews can omit
// serde-defaulted fields. Derive that list from the owner so the output stays strict.
fn uninstall_plan_input() -> String {
    use syn::{punctuated::Punctuated, Meta, Token};
    let source = syn::parse_file(include_str!(
        "../../../crates/engines/installer/src/uninstall.rs"
    ))
    .unwrap();
    let plan = source
        .items
        .into_iter()
        .find_map(|i| match i {
            Item::Struct(s) if s.ident == "UninstallPlan" => Some(s),
            _ => None,
        })
        .unwrap();
    let mut defaults = Vec::new();
    for f in plan.fields {
        let attrs: Vec<_> = f
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("serde"))
            .flat_map(|a| {
                a.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
                    .unwrap()
            })
            .collect();
        if attrs.iter().any(|attr| attr.path().is_ident("default")) {
            assert!(
                !attrs
                    .iter()
                    .any(|a| a.path().is_ident("rename") || a.path().is_ident("alias")),
                "account for renamed or aliased input keys before regenerating UninstallPlanInput"
            );
            defaults.push(format!(
                "\"{}\"",
                f.ident.unwrap().to_string().to_lower_camel_case()
            ));
        }
    }
    let keys = if defaults.is_empty() {
        "never".into()
    } else {
        defaults.join(" | ")
    };
    format!("type DefaultedPlanKeys = {keys};\nexport type UninstallPlanInput = Omit<UninstallPlan, DefaultedPlanKeys> & Partial<Pick<UninstallPlan, DefaultedPlanKeys>>;\n\n")
}

pub fn generated() -> String {
    // Tauri's JSON envelope serializes integer counters as JSON numbers.
    let mut declarations = Declarations {
        config: Config::new().with_large_int("number"),
        types: BTreeMap::new(),
    };
    macro_rules! roots { ($($ty:ty),+ $(,)?) => { $( declarations.visit::<$ty>(); )+ } }
    roots!(
        DowngradeSnapshot,
        DowngradeSnapshotPreview,
        ReplacementRequest,
        ReplacementPreview,
        ReplacementStatus,
        ReplacementTrack,
        AcceptUnverifiedVersionReport,
        AllAppsScanReport,
        CompatibilityReport,
        ConfigPluginAction,
        AsarSummary,
        AuditRecord,
        CodexAccountSidebarPreview,
        CodexPortableCloneReport,
        CodexLocalizeResult,
        CodexRestoreResult,
        TxJournal,
        RecoveryOutcome,
        ModelsCheckReport,
        VerificationSelection,
        VerificationEstimate,
        VerificationEvidence,
        ProcessCheckReport,
        CloseAppProcessesReport,
        PackSummary,
        LocalizationTerm,
        RemotePackSyncReport,
        ClearOverridePacksReport,
        ManagedInstallRecord,
        FetchedCatalogManifest,
        CachedCatalogArtifact,
        CatalogDownloadResult,
        VerifiedInstallerLaunchResult,
        ManagerVersionInfo,
        ManagerUpdateCheckReport,
        ManagerUpdateDownloadResult,
        CodexArchiveInstallResult,
        CodexStoreUpgradeResult,
        UninstallSelection,
        UninstallPlan,
        UninstallExecutionReport,
        DeepCleanSelection,
        DeepCleanPlan,
        DeepCleanExecutionReport,
        ActiveOperationSnapshot,
        QuitPolicy,
        OperationProgress,
        CancelOutcome,
        CodexPortableLaunchSpec,
        LaunchDesktopAppReport,
        CodexNativeMcpInstallReport,
        ClaudeLocalizeResult,
        ClaudePortalApplyResult,
        ClaudePortalRemoveResult,
        ClaudePortableCloneReport,
        ClaudeRuntimeRequest,
        ClaudeRuntimeStatus,
        ClaudeProtocolApplyResult,
        ClientProtocolStatus,
        ClaudeStatusLineApplyResult,
        ClaudeStatusLineRemoveResult,
        AntigravityLocalizeResult,
        AntigravityRestoreResult,
        AntigravityAppPluginInstallResult,
        AntigravityPortalApplyResult,
        AntigravityPortalRemoveResult,
        ConfigHealthReport,
        IpcError,
        ConnectionRequestWire,
        CcSwitchProvider,
        PendingConnectionImport,
        PortalClient,
        PortalAccountStatus,
        ProfileAmount,
        ConnectionClient,
        ConnectionSlot,
        SwitchPreview,
        StagedProviderPreview,
        ConnectionStatus,
        SavedConnectionProfile,
        BuildFlavor
    );
    let mut output = String::from("// Generated by cargo run -p cca-app-manager --example export_ipc.\n// Edit the Rust declarations and regenerate this file.\nimport type { Channel } from \"@tauri-apps/api/core\";\n\n");
    for declaration in declarations.types.values() {
        output.push_str("export ");
        for line in declaration.lines() {
            writeln!(output, "{}", line.trim_end()).unwrap();
        }
        output.push('\n');
    }
    output.push_str(&uninstall_plan_input());
    output.push_str("export interface IpcCommands {\n");
    for (name, cmd) in commands() {
        let args = if cmd.arguments.is_empty() {
            String::from("Record<string, never>")
        } else {
            let fields: Vec<_> = cmd
                .arguments
                .iter()
                .map(|arg| {
                    format!(
                        "{}{}: {}",
                        arg.name,
                        if arg.optional { "?" } else { "" },
                        arg.ty
                    )
                })
                .collect();
            format!("{{ {} }}", fields.join("; "))
        };
        writeln!(
            output,
            "  {name}: {{ args: {args}; result: {} }};",
            cmd.result
        )
        .unwrap();
    }
    output.push_str("}\n");
    output
}

pub fn output_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src/shared/ipc/generated.ts")
}
