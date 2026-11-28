//! Sound, fail-closed Antigravity Electron `preload.js` entrypoint resolver built on `oxc_parser`.
//!
//! Responsibilities:
//! - Inspect `app.asar` entries (excluding `node_modules/` and symlinks/unpacked files) to discover
//!   candidate `preload.js` files.
//! - When multiple `preload.js` files exist, parse `package.json`'s resolved `main` JS entrypoint
//!   using a full ECMAScript AST (`oxc_parser`) and prove whether ALL reachable `BrowserWindow`
//!   constructions resolve to a single archive `preload.js` path.
//! - Uses append-only lexical environment (`envs`) and object/slot arenas (`slots`, `objects`) —
//!   NEVER pops environments — making dangling scope indices or panics structurally impossible
//!   even when deferred callbacks outlive enclosing functions (e.g. `boot()` -> `app.whenReady().then(...)`).
//! - Tracks arbitrary object properties (`props` / `ever_props`), array containers (`[cfg]`),
//!   recursive alias tainting, flow-sensitive synchronous state (`current`), monotone lifetime
//!   history (`ever_*`), AND strict ECMAScript own-property-only semantics for `{ ...src }` and
//!   `Object.assign(target, src)` (never copying inherited `proto_parent` properties while still
//!   walking `proto_parent` on property reads and `new BrowserWindow(...)`).
//! - Any unprovable callback timing, container escape, alias mutation, or prototype/meta-programming
//!   hazard fails closed with `AntigravityError::AmbiguousPreloadEntrypoints`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{HashMap, HashSet};

use asar_core::parse_asar_bytes;
use i18n_pack::js_module_resolver::{
    canonical_module_cache_key_for_format, is_node_builtin_specifier,
    resolve_relative_url_to_archive_path, ArchiveModuleIndex, ResolveOutcome,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_span::SourceType;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};

use crate::{AntigravityError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MainPreloadScan {
    pub resolved_targets: Vec<String>,
    pub saw_unresolvable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
struct EnvId(usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
struct SlotId(usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
struct ObjId(usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
struct FnId(usize);

#[derive(Debug, Clone)]
enum RetObjItem {
    Prop(String, RetExpr),
    Spread(RetExpr),
}

/// Symbolic return expression captured inside a function/arrow and evaluated LIVE against the
/// current `slots` / `objects` state at every call site (so mutable fields like `holder.value`,
/// `{ value: holder.value }`, or `[holder.value]` initialized to `null` at definition time and
/// assigned `reg` before the call NEVER yield a stale `Val::Nullish`).
#[derive(Debug, Clone)]
enum RetExpr {
    /// Syntax-proven constant `null` / unshadowed `undefined` / bare `return;`.
    Nullish,
    /// Immutable constant primitive/function value (string/path/fn — NEVER a mutable `ObjId`!).
    Const(Val),
    /// Live lookup of an outer lexical binding slot (`return reg;`).
    Slot(SlotId),
    /// Live property access on a sub-expression (`return holder.value;`, `return a?.b[0];`).
    Prop {
        base: Box<RetExpr>,
        prop: Option<String>,
        optional: bool,
    },
    /// Live call to a sub-expression (`return getInner();`, `return holder.get();`).
    Call { callee: Box<RetExpr> },
    /// Conditional / logical join of two live return expressions.
    Branch(Box<RetExpr>, Box<RetExpr>),
    /// Fresh object literal `{ k: expr, ...sp }` materialized LIVE at each call site.
    Object {
        items: Vec<RetObjItem>,
        has_dynamic: bool,
    },
    /// Fresh array literal `[expr, ...]` materialized LIVE at each call site.
    Array {
        elems: Vec<RetExpr>,
        has_spread: bool,
    },
    /// Unshadowed global/required `node:path` module reference (checked against `path_module_mutated`
    /// LIVE at call time).
    GlobalPath,
    /// Live `p.join(...)` / `p.resolve(...)` call evaluated against current `recv` slot,
    /// `path_module_mutated`, and `dirname_mutated` at each call site.
    PathCall {
        recv: Box<RetExpr>,
        resolved_path: String,
        has_backslash: bool,
    },
    /// Live `__dirname + "/..."` / `` `${__dirname}/...` `` expression checked against
    /// `dirname_mutated` at call time.
    DirnamePath(String),
    /// Unmodeled / parameter-dependent expression — resolves to `Val::Unknown` (NEVER `Nullish`).
    Dynamic,
}

#[derive(Debug, Clone, Default)]
struct ObjDiff {
    tainted: bool,
    preload: Option<(PathLattice, PathLattice)>,
    web_prefs: Option<(Val, Val)>,
    props: Vec<(String, Val, Val)>,
    nested_objs: Vec<ObjId>,
}

#[derive(Debug, Clone, Default)]
struct StateEffect {
    obj_changes: Vec<(ObjId, ObjDiff)>,
    slot_changes: Vec<(SlotId, Val, Val)>,
    path_module_mutated: bool,
    dirname_mutated: bool,
    saw_global_unresolvable: bool,
    cache_mutated: bool,
}

struct StateSnapshot {
    objects: Vec<ObjState>,
    slots: Vec<SlotState>,
    event_emitters: Vec<EventEmitterState>,
    generators: Vec<GeneratorInstance>,
    path_module_mutated: bool,
    dirname_mutated: bool,
    saw_global_unresolvable: bool,
    cache_mutated: bool,
}

#[derive(Debug, Clone, Default)]
struct EventEmitterState {
    listeners: HashMap<String, Vec<(FnId, bool)>>,
    dynamic_listeners: Vec<(FnId, bool)>,
}

#[derive(Debug, Clone)]
struct GeneratorInstance {
    fid: FnId,
    next_count: usize,
    done: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum SwitchConst {
    Num(f64),
    Str(String),
    Bool(bool),
    Null,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct StmtFlow {
    always_exits_fn: bool,
    always_abrupt: bool,
    always_throws: bool,
    /// When `always_abrupt` is caused solely by `break`, records `Some(None)` for unlabeled break
    /// or `Some(Some(label))` for labeled `break label;`.
    break_target: Option<Option<String>>,
    /// When `always_abrupt` is caused solely by `continue`, records `Some(None)` for unlabeled
    /// continue or `Some(Some(label))` for labeled `continue label;`.
    continue_target: Option<Option<String>>,
}

#[derive(Debug, Clone)]
enum SuperCallArg {
    Param(usize),
    Deferred(DeferredVal),
    Unknown,
}

#[derive(Debug, Clone)]
struct ParamPatternEffect {
    param_idx: usize,
    prop_path: Option<Vec<String>>,
    effect: BindingEffect,
}

#[derive(Debug, Clone)]
enum BindingEffect {
    Default(FnId),
    Iterate,
}

#[derive(Debug, Clone)]
struct LoadedModuleInfo {
    module_rel: String,
    is_esm: bool,
    cjs_exports: Val,
    cjs_module_obj: Option<ObjId>,
    esm_exports_obj: ObjId,
    esm_export_slots: HashMap<String, SlotId>,
    init_fn_id: FnId,
}

#[derive(Debug, Clone, Default)]
struct BrowserWindowSubclassInfo {
    super_calls: Vec<SuperCallArg>,
    unresolvable: bool,
    param_defaults: Vec<Option<DeferredVal>>,
    param_default_fns: Vec<(usize, FnId)>,
    param_pattern_effects: Vec<ParamPatternEffect>,
    ctor_body_fn: Option<FnId>,
    instance_field_fns: Vec<FnId>,
    instance_effect: StateEffect,
    callees: Vec<FnId>,
    static_methods: HashMap<String, FnId>,
    static_getters: HashMap<String, FnId>,
    static_props: HashMap<String, Val>,
}

#[derive(Debug, Clone, Default)]
struct LocalClassInfo {
    instance_field_fns: Vec<FnId>,
    instance_effect: StateEffect,
    ctor_fn: Option<FnId>,
    methods: HashMap<String, FnId>,
    instance_getters: HashMap<String, FnId>,
    static_methods: HashMap<String, FnId>,
    static_getters: HashMap<String, FnId>,
    static_props: HashMap<String, Val>,
    callees: Vec<FnId>,
}

#[derive(Debug, Clone, Default)]
struct FnRetInfo {
    /// Recorded `(expr, is_weak_branch)` return paths evaluated live at each call site.
    ret_exprs: Vec<(RetExpr, bool)>,
    /// Outer-scope binding slots referenced by any return path (for escape tainting).
    ret_slots: Vec<SlotId>,
    has_return: bool,
    has_complex_hoisted_return: bool,
    has_hoisted_body_mutation: bool,
    param_has_default: Vec<bool>,
    param_has_pattern_effect: Vec<bool>,
    param_default_fns: Vec<(usize, FnId)>,
    param_pattern_effects: Vec<ParamPatternEffect>,
    body_effect: StateEffect,
    /// `(preload, is_must_in_fn)` recorded during this function's body.
    window_preloads: Vec<(PathLattice, bool)>,
    /// `(deferred_val, is_must_in_fn)` recorded during this function's body.
    deferred_windows: Vec<(DeferredVal, bool)>,
    /// `(callee_fn_id, is_must_in_fn)` edges called by this function.
    callees: Vec<(FnId, bool)>,
    is_generator: bool,
    /// Top-level yield-split execution segments for generator functions (`function*`).
    generator_segments: Vec<FnId>,
    /// True if a `yield` occurs inside nested control flow / expressions of a generator.
    generator_has_nested_yield: bool,
    body_evaluated: bool,
}

impl Default for Val {
    fn default() -> Self {
        Self::Absent
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PathLattice {
    Absent,
    Known(String),
    Unknown,
}

impl PathLattice {
    fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Absent, x) | (x, Self::Absent) => x.clone(),
            (Self::Known(a), Self::Known(b)) if a == b => Self::Known(a.clone()),
            _ => Self::Unknown,
        }
    }

    fn join_strict(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Absent, Self::Absent) => Self::Absent,
            (Self::Known(a), Self::Known(b)) if a == b => Self::Known(a.clone()),
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NativeApi {
    Array,
    ArrayFrom,
    ElectronApp,
    ReadyPromise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Val {
    Absent,
    /// Proven `undefined` (short-circuits `?.` AND triggers default parameter initializers).
    Nullish,
    /// Proven `null` (short-circuits `?.`, does NOT trigger default parameter initializers!).
    Null,
    /// Proven defined non-nullish primitive literal (number/boolean/bigint: does NOT trigger default params).
    PrimitiveNonUndefined,
    Unknown,
    LocalParam,
    KnownPath(String),
    RawString(String),
    Obj(ObjId),
    /// Conservative set of tracked objects this value may alias (e.g. from conditional/logical
    /// joins, dynamic property reads, optional chains over uncertain bases, or spread arrays).
    /// Ensures aliasing NEVER collapses tracked objects into an amnesiac `Unknown`!
    MaybeObjs(Vec<ObjId>),
    /// Tracked function/arrow value whose return provenance (including outer-scope aliases) is
    /// stored in `PreloadAnalyzer::fns`.
    Fn(FnId),
    /// A property descriptor on a modeled class prototype. Reading it invokes the getter.
    Getter(FnId),
    BrowserWindowCtor,
    /// `class W extends BrowserWindow { constructor(...) { super(...); } }`
    BrowserWindowSubclass(usize),
    /// `BrowserWindow.bind(thisArg, arg0, ...)` preserving the bound first argument (if any).
    BoundBrowserWindowCtor(Box<Val>),
    ElectronModule,
    Native(NativeApi),
    /// Locally defined class/constructor proven NOT to be Electron's `BrowserWindow` (so
    /// `new fake.BrowserWindow(...)` and shadowed `class BrowserWindow {}` never forge entries).
    LocalClass(usize),
    PathModule,
    /// `path.posix` / `require("path/posix")`: preserves literal backslashes instead of normalizing them.
    PathPosixModule,
    ReflectModule,
    ReflectConstruct,
    ReflectApply,
    /// `Function`, `Function.prototype`, and its `.bind`/`.call`/`.apply` methods.
    FunctionModule,
    FunctionProto,
    FnProtoBind,
    FnProtoCall,
    FnProtoApply,
    /// `Function.prototype.call.bind(target)` forwarding `target.call(arg0, ...rest)`.
    BoundFnProtoCall(Box<Val>),
    /// `process` global and `process.getBuiltinModule`.
    ProcessModule,
    ProcessGetBuiltinModule,
    /// `node:module` / `module` namespace and `createRequire`.
    NodeModuleModule,
    CreateRequireFn,
    /// Standalone CommonJS `require` bound permanently to its defining module's directory.
    RequireFn(String),
    /// `module.require` method whose resolution directory comes from its `this` module receiver!
    ModuleRequireMethod(String),
    /// `require.bind(thisArg, spec)` carrying an already-bound module specifier.
    BoundRequireFn(String, Option<String>),
    /// CommonJS `require.resolve` bound to its defining module's directory.
    RequireResolveFn(String),
    /// Live `require.cache` / `Module._cache` map.
    RequireCache,
    /// `require.main` object exposing `.require` anchored at the app's entry main dir.
    RequireMainObj,
    /// `import.meta` object exposing `.url`.
    ImportMetaObj,
    /// `import.meta.url` or `new URL(rel, base)` pointing at an archive file or directory.
    FileUrl {
        path: String,
        is_dir: bool,
    },
    /// Per-call generator iterator instance (`PreloadAnalyzer::generators` index).
    GeneratorObj(usize),
    /// `node:events` `EventEmitter` constructor (also default export of `require('node:events')`).
    EventEmitterCtor,
    /// Tracked `new EventEmitter()` instance storing registered listeners until `.emit(...)`.
    EventEmitterObj(usize),
}

fn is_nullish(val: &Val) -> bool {
    matches!(val, Val::Nullish | Val::Null)
}

fn is_definitely_non_nullish(val: &Val) -> bool {
    matches!(
        val,
        Val::PrimitiveNonUndefined
            | Val::Native(_)
            | Val::Obj(_)
            | Val::Fn(_)
            | Val::KnownPath(_)
            | Val::RawString(_)
            | Val::BrowserWindowCtor
            | Val::BrowserWindowSubclass(_)
            | Val::BoundBrowserWindowCtor(_)
            | Val::ElectronModule
            | Val::LocalClass(_)
            | Val::PathModule
            | Val::PathPosixModule
            | Val::ReflectModule
            | Val::ReflectConstruct
            | Val::ReflectApply
            | Val::FunctionModule
            | Val::FunctionProto
            | Val::FnProtoBind
            | Val::FnProtoCall
            | Val::FnProtoApply
            | Val::BoundFnProtoCall(_)
            | Val::ProcessModule
            | Val::ProcessGetBuiltinModule
            | Val::NodeModuleModule
            | Val::CreateRequireFn
            | Val::RequireFn(_)
            | Val::ModuleRequireMethod(_)
            | Val::BoundRequireFn(_, _)
            | Val::RequireResolveFn(_)
            | Val::RequireCache
            | Val::RequireMainObj
            | Val::ImportMetaObj
            | Val::FileUrl { .. }
            | Val::GeneratorObj(_)
            | Val::EventEmitterCtor
            | Val::EventEmitterObj(_)
    )
}

fn is_definitely_defined(val: &Val) -> bool {
    matches!(val, Val::Null) || is_definitely_non_nullish(val)
}

fn collect_val_objs(val: &Val, out: &mut Vec<ObjId>) {
    match val {
        Val::Obj(id) => {
            if !out.contains(id) {
                out.push(*id);
            }
        }
        Val::MaybeObjs(ids) => {
            for id in ids {
                if !out.contains(id) {
                    out.push(*id);
                }
            }
        }
        Val::BoundBrowserWindowCtor(inner) => collect_val_objs(inner, out),
        _ => {}
    }
}

fn join_maybe_objs(a: &Val, b: &Val) -> Val {
    let mut ids = Vec::new();
    collect_val_objs(a, &mut ids);
    collect_val_objs(b, &mut ids);
    if ids.is_empty() {
        Val::Unknown
    } else {
        Val::MaybeObjs(ids)
    }
}

impl Val {
    /// Monotone join for lifetime uncertainty.
    fn join_weak(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Absent, x) | (x, Self::Absent) => x.clone(),
            (Self::Nullish, Self::Nullish) => Self::Nullish,
            (Self::Null, Self::Null) => Self::Null,
            (Self::PrimitiveNonUndefined, Self::PrimitiveNonUndefined) => {
                Self::PrimitiveNonUndefined
            }
            (Self::KnownPath(a), Self::KnownPath(b)) if a == b => Self::KnownPath(a.clone()),
            (Self::RawString(a), Self::RawString(b)) if a == b => Self::RawString(a.clone()),
            (Self::Obj(a), Self::Obj(b)) if a == b => Self::Obj(*a),
            (Self::Fn(a), Self::Fn(b)) if a == b => Self::Fn(*a),
            (Self::BrowserWindowCtor, Self::BrowserWindowCtor) => Self::BrowserWindowCtor,
            (Self::BrowserWindowSubclass(a), Self::BrowserWindowSubclass(b)) if a == b => {
                Self::BrowserWindowSubclass(*a)
            }
            (Self::BoundBrowserWindowCtor(a), Self::BoundBrowserWindowCtor(b)) if a == b => {
                Self::BoundBrowserWindowCtor(a.clone())
            }
            (Self::ElectronModule, Self::ElectronModule) => Self::ElectronModule,
            (Self::Native(a), Self::Native(b)) if a == b => Self::Native(a.clone()),
            (Self::LocalClass(a), Self::LocalClass(b)) if a == b => Self::LocalClass(*a),
            (Self::PathModule, Self::PathModule) => Self::PathModule,
            (Self::PathPosixModule, Self::PathPosixModule) => Self::PathPosixModule,
            (Self::ReflectModule, Self::ReflectModule) => Self::ReflectModule,
            (Self::ReflectConstruct, Self::ReflectConstruct) => Self::ReflectConstruct,
            (Self::ReflectApply, Self::ReflectApply) => Self::ReflectApply,
            (Self::FunctionModule, Self::FunctionModule) => Self::FunctionModule,
            (Self::FunctionProto, Self::FunctionProto) => Self::FunctionProto,
            (Self::FnProtoBind, Self::FnProtoBind) => Self::FnProtoBind,
            (Self::FnProtoCall, Self::FnProtoCall) => Self::FnProtoCall,
            (Self::FnProtoApply, Self::FnProtoApply) => Self::FnProtoApply,
            (Self::BoundFnProtoCall(a), Self::BoundFnProtoCall(b)) if a == b => {
                Self::BoundFnProtoCall(a.clone())
            }
            (Self::ProcessModule, Self::ProcessModule) => Self::ProcessModule,
            (Self::ProcessGetBuiltinModule, Self::ProcessGetBuiltinModule) => {
                Self::ProcessGetBuiltinModule
            }
            (Self::NodeModuleModule, Self::NodeModuleModule) => Self::NodeModuleModule,
            (Self::CreateRequireFn, Self::CreateRequireFn) => Self::CreateRequireFn,
            (Self::RequireFn(a), Self::RequireFn(b)) if a == b => Self::RequireFn(a.clone()),
            (Self::ModuleRequireMethod(a), Self::ModuleRequireMethod(b)) if a == b => {
                Self::ModuleRequireMethod(a.clone())
            }
            (Self::BoundRequireFn(a, sa), Self::BoundRequireFn(b, sb)) if a == b && sa == sb => {
                Self::BoundRequireFn(a.clone(), sa.clone())
            }
            (Self::RequireResolveFn(a), Self::RequireResolveFn(b)) if a == b => {
                Self::RequireResolveFn(a.clone())
            }
            (Self::RequireCache, Self::RequireCache) => Self::RequireCache,
            (Self::RequireMainObj, Self::RequireMainObj) => Self::RequireMainObj,
            (Self::ImportMetaObj, Self::ImportMetaObj) => Self::ImportMetaObj,
            (
                Self::FileUrl {
                    path: a,
                    is_dir: da,
                },
                Self::FileUrl {
                    path: b,
                    is_dir: db,
                },
            ) if a == b && da == db => Self::FileUrl {
                path: a.clone(),
                is_dir: *da,
            },
            (Self::GeneratorObj(a), Self::GeneratorObj(b)) if a == b => Self::GeneratorObj(*a),
            (Self::EventEmitterCtor, Self::EventEmitterCtor) => Self::EventEmitterCtor,
            (Self::EventEmitterObj(a), Self::EventEmitterObj(b)) if a == b => {
                Self::EventEmitterObj(*a)
            }
            _ => join_maybe_objs(self, other),
        }
    }

    /// Join across two potentially reached states where Absent vs Present is itself ambiguous.
    fn join_branch(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Absent, Self::Absent) => Self::Absent,
            (Self::Nullish, Self::Nullish) => Self::Nullish,
            (Self::Null, Self::Null) => Self::Null,
            (Self::PrimitiveNonUndefined, Self::PrimitiveNonUndefined) => {
                Self::PrimitiveNonUndefined
            }
            (Self::KnownPath(a), Self::KnownPath(b)) if a == b => Self::KnownPath(a.clone()),
            (Self::RawString(a), Self::RawString(b)) if a == b => Self::RawString(a.clone()),
            (Self::Obj(a), Self::Obj(b)) if a == b => Self::Obj(*a),
            (Self::Fn(a), Self::Fn(b)) if a == b => Self::Fn(*a),
            (Self::BrowserWindowCtor, Self::BrowserWindowCtor) => Self::BrowserWindowCtor,
            (Self::BrowserWindowSubclass(a), Self::BrowserWindowSubclass(b)) if a == b => {
                Self::BrowserWindowSubclass(*a)
            }
            (Self::BoundBrowserWindowCtor(a), Self::BoundBrowserWindowCtor(b)) if a == b => {
                Self::BoundBrowserWindowCtor(a.clone())
            }
            (Self::ElectronModule, Self::ElectronModule) => Self::ElectronModule,
            (Self::LocalClass(a), Self::LocalClass(b)) if a == b => Self::LocalClass(*a),
            (Self::Native(a), Self::Native(b)) if a == b => Self::Native(a.clone()),
            (Self::PathModule, Self::PathModule) => Self::PathModule,
            (Self::PathPosixModule, Self::PathPosixModule) => Self::PathPosixModule,
            (Self::ReflectModule, Self::ReflectModule) => Self::ReflectModule,
            (Self::ReflectConstruct, Self::ReflectConstruct) => Self::ReflectConstruct,
            (Self::ReflectApply, Self::ReflectApply) => Self::ReflectApply,
            (Self::FunctionModule, Self::FunctionModule) => Self::FunctionModule,
            (Self::FunctionProto, Self::FunctionProto) => Self::FunctionProto,
            (Self::FnProtoBind, Self::FnProtoBind) => Self::FnProtoBind,
            (Self::FnProtoCall, Self::FnProtoCall) => Self::FnProtoCall,
            (Self::FnProtoApply, Self::FnProtoApply) => Self::FnProtoApply,
            (Self::BoundFnProtoCall(a), Self::BoundFnProtoCall(b)) if a == b => {
                Self::BoundFnProtoCall(a.clone())
            }
            (Self::ProcessModule, Self::ProcessModule) => Self::ProcessModule,
            (Self::ProcessGetBuiltinModule, Self::ProcessGetBuiltinModule) => {
                Self::ProcessGetBuiltinModule
            }
            (Self::NodeModuleModule, Self::NodeModuleModule) => Self::NodeModuleModule,
            (Self::CreateRequireFn, Self::CreateRequireFn) => Self::CreateRequireFn,
            (Self::RequireFn(a), Self::RequireFn(b)) if a == b => Self::RequireFn(a.clone()),
            (Self::ModuleRequireMethod(a), Self::ModuleRequireMethod(b)) if a == b => {
                Self::ModuleRequireMethod(a.clone())
            }
            (Self::BoundRequireFn(a, sa), Self::BoundRequireFn(b, sb)) if a == b && sa == sb => {
                Self::BoundRequireFn(a.clone(), sa.clone())
            }
            (Self::RequireResolveFn(a), Self::RequireResolveFn(b)) if a == b => {
                Self::RequireResolveFn(a.clone())
            }
            (Self::RequireCache, Self::RequireCache) => Self::RequireCache,
            (Self::RequireMainObj, Self::RequireMainObj) => Self::RequireMainObj,
            (Self::ImportMetaObj, Self::ImportMetaObj) => Self::ImportMetaObj,
            (
                Self::FileUrl {
                    path: a,
                    is_dir: da,
                },
                Self::FileUrl {
                    path: b,
                    is_dir: db,
                },
            ) if a == b && da == db => Self::FileUrl {
                path: a.clone(),
                is_dir: *da,
            },
            (Self::GeneratorObj(a), Self::GeneratorObj(b)) if a == b => Self::GeneratorObj(*a),
            (Self::EventEmitterCtor, Self::EventEmitterCtor) => Self::EventEmitterCtor,
            (Self::EventEmitterObj(a), Self::EventEmitterObj(b)) if a == b => {
                Self::EventEmitterObj(*a)
            }
            _ => join_maybe_objs(self, other),
        }
    }
}

struct EnvNode {
    parent: Option<EnvId>,
    /// True for script/module root, function/arrow bodies, and class static blocks (the ECMAScript
    /// `VariableEnvironment` target for `var` hoisting); false for lexical block scopes (`{}`/`if`/`for`).
    is_var_scope: bool,
    bindings: HashMap<String, SlotId>,
}

#[derive(Debug, Clone)]
struct SlotState {
    current: Val,
    ever: Val,
    initialized: bool,
}

impl SlotState {
    fn uninit() -> Self {
        Self {
            current: Val::Absent,
            ever: Val::Absent,
            initialized: false,
        }
    }

    fn assign(&mut self, next: Val, weak: bool) {
        if !self.initialized {
            self.initialized = true;
            if weak {
                self.current = Val::Absent.join_branch(&next);
                self.ever = self.ever.join_weak(&next);
            } else {
                self.current = next.clone();
                self.ever = self.ever.join_weak(&next);
            }
        } else if weak {
            self.current = self.current.join_branch(&next);
            self.ever = self.ever.join_weak(&next);
        } else {
            self.current = next.clone();
            self.ever = self.ever.join_weak(&next);
        }
    }

    fn init_param(&mut self) {
        self.initialized = true;
        self.current = Val::LocalParam;
        self.ever = Val::LocalParam;
    }
}

#[derive(Debug, Clone)]
struct ObjState {
    preload: PathLattice,
    ever_preload: PathLattice,
    web_prefs: Val,
    ever_web_prefs: Val,
    /// Arbitrary named/indexed own properties (e.g. `registry.prefs`, `list["0"]`) so aliases
    /// through wrapper objects or arrays remain tracked!
    props: HashMap<String, Val>,
    ever_props: HashMap<String, Val>,
    /// Live ESM namespace bindings (`export let cfg = ...` -> `SlotId` in `PreloadAnalyzer::slots`).
    live_slots: HashMap<String, SlotId>,
    /// Origin provenance for ESM exports: `Some((origin_module_rel, origin_name))` when unambiguous,
    /// or `None` when two distinct `export *` origins conflict and must be omitted per ES spec.
    export_origins: HashMap<String, Option<(String, String)>>,
    /// Export names explicitly declared by this module (always override `export *`).
    explicit_exports: HashSet<String>,
    /// For CommonJS `module` objects, records the defining module's directory so
    /// `module.require.bind(other)` / `module.require.call(other, spec)` resolves from `other`!
    module_dir: Option<String>,
    proto_parent: Option<ObjId>,
    /// Original length of a fresh built-in array. Ordinary array-like objects can have
    /// arbitrary iterator, next and return methods.
    array_len: Option<usize>,
    tainted: bool,
    /// All `ObjId`s stored inside this object/array (for recursive taint propagation).
    nested_objs: Vec<ObjId>,
}

impl ObjState {
    fn empty(proto_parent: Option<ObjId>) -> Self {
        Self {
            preload: PathLattice::Absent,
            ever_preload: PathLattice::Absent,
            web_prefs: Val::Absent,
            ever_web_prefs: Val::Absent,
            props: HashMap::new(),
            ever_props: HashMap::new(),
            live_slots: HashMap::new(),
            export_origins: HashMap::new(),
            explicit_exports: HashSet::new(),
            module_dir: None,
            proto_parent,
            array_len: None,
            tainted: false,
            nested_objs: Vec::new(),
        }
    }

    fn record_nested(&mut self, val: &Val) {
        collect_val_objs(val, &mut self.nested_objs);
    }

    fn finalize_fresh(&mut self) {
        self.ever_preload = self.preload.clone();
        self.ever_web_prefs = self.web_prefs.clone();
        self.ever_props = self.props.clone();
    }
}

/// Owned, allocator-independent snapshot of an argument passed to a deferred `new BrowserWindow(...)`.
/// References only append-only `SlotId` / `ObjId` handles (never popped scope indices!).
#[derive(Debug, Clone)]
enum DeferredVal {
    Absent,
    Unknown,
    KnownPath(String),
    Obj(ObjId),
    Slot(SlotId),
    InlineObj {
        preload: Box<DeferredVal>,
        web_prefs: Box<DeferredVal>,
        spreads: Vec<DeferredVal>,
        tainted: bool,
    },
    PropAccess {
        base: Box<DeferredVal>,
        prop: String,
    },
    GlobalPath,
    PathCall {
        recv: Box<DeferredVal>,
        resolved_path: String,
        has_backslash: bool,
    },
}

fn is_absolute_path_segment(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    seg.starts_with('/')
        || seg.starts_with('\\')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

fn normalize_archive_rel_path(base_dir: &str, raw_rel: &str) -> Option<String> {
    let cleaned = raw_rel.replace('\\', "/");
    if cleaned.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if !base_dir.is_empty() {
        for seg in base_dir.split('/').filter(|s| !s.is_empty()) {
            parts.push(seg.to_string());
        }
    }
    for seg in cleaned.trim_start_matches('/').split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other.to_string()),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn parse_js<'a>(allocator: &'a Allocator, source: &'a str) -> Option<Program<'a>> {
    for source_type in [
        SourceType::mjs().with_jsx(true),
        SourceType::cjs().with_jsx(true),
        SourceType::script().with_jsx(true),
    ] {
        let ret = Parser::new(allocator, source, source_type).parse();
        if !ret.fatal_error && ret.diagnostics.is_empty() {
            return Some(ret.program);
        }
    }
    None
}

fn pattern_has_deferred_effect(pat: &BindingPattern<'_>) -> bool {
    match pat {
        BindingPattern::AssignmentPattern(_) => true,
        BindingPattern::BindingIdentifier(_) => false,
        BindingPattern::ObjectPattern(obj) => {
            obj.properties
                .iter()
                .any(|p| pattern_has_deferred_effect(&p.value))
                || obj
                    .rest
                    .as_ref()
                    .is_some_and(|r| pattern_has_deferred_effect(&r.argument))
        }
        BindingPattern::ArrayPattern(_) => true,
    }
}

fn unwrap_paren<'a, 'b>(mut expr: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        match expr {
            Expression::ParenthesizedExpression(p) => expr = &p.expression,
            Expression::TSAsExpression(t) => expr = &t.expression,
            Expression::TSSatisfiesExpression(t) => expr = &t.expression,
            Expression::TSNonNullExpression(t) => expr = &t.expression,
            Expression::TSTypeAssertion(t) => expr = &t.expression,
            Expression::TSInstantiationExpression(t) => expr = &t.expression,
            _ => return expr,
        }
    }
}

fn static_string_expr(expr: &Expression<'_>) -> Option<String> {
    match unwrap_paren(expr) {
        Expression::StringLiteral(s) => s.value.as_str().map(str::to_owned),
        Expression::NumericLiteral(n) => {
            if n.value.fract() == 0.0 && n.value >= 0.0 {
                Some(format!("{}", n.value as u64))
            } else {
                None
            }
        }
        Expression::TemplateLiteral(t) if t.expressions.is_empty() && t.quasis.len() == 1 => t
            .quasis[0]
            .value
            .cooked
            .as_ref()
            .and_then(|c| c.as_str())
            .map(str::to_owned),
        _ => None,
    }
}

fn expr_is_import_meta_url(expr: &Expression<'_>) -> bool {
    match unwrap_paren(expr) {
        Expression::StaticMemberExpression(m) if m.property.name.as_str() == "url" => {
            matches!(unwrap_paren(&m.object), Expression::ImportMeta(_))
        }
        _ => false,
    }
}

fn member_prop_name<'a, 'b>(
    expr: &'b Expression<'a>,
) -> Option<(&'b Expression<'a>, Option<String>)> {
    match unwrap_paren(expr) {
        Expression::StaticMemberExpression(m) => {
            Some((&m.object, Some(m.property.name.as_str().to_owned())))
        }
        Expression::ComputedMemberExpression(m) => {
            Some((&m.object, static_string_expr(&m.expression)))
        }
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::StaticMemberExpression(m) => {
                Some((&m.object, Some(m.property.name.as_str().to_owned())))
            }
            ChainElement::ComputedMemberExpression(m) => {
                Some((&m.object, static_string_expr(&m.expression)))
            }
            ChainElement::TSNonNullExpression(t) => member_prop_name(&t.expression),
            _ => None,
        },
        _ => None,
    }
}

fn expr_touches_prototype_chain(expr: &Expression<'_>) -> bool {
    match unwrap_paren(expr) {
        Expression::StaticMemberExpression(m) => {
            matches!(m.property.name.as_str(), "prototype" | "__proto__")
                || expr_touches_prototype_chain(&m.object)
        }
        Expression::ComputedMemberExpression(m) => {
            static_string_expr(&m.expression).is_some_and(|s| s == "prototype" || s == "__proto__")
                || expr_touches_prototype_chain(&m.object)
        }
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::StaticMemberExpression(m) => {
                matches!(m.property.name.as_str(), "prototype" | "__proto__")
                    || expr_touches_prototype_chain(&m.object)
            }
            ChainElement::ComputedMemberExpression(m) => {
                static_string_expr(&m.expression)
                    .is_some_and(|s| s == "prototype" || s == "__proto__")
                    || expr_touches_prototype_chain(&m.object)
            }
            ChainElement::TSNonNullExpression(t) => expr_touches_prototype_chain(&t.expression),
            _ => false,
        },
        _ => false,
    }
}

struct PreloadAnalyzer<'s> {
    entry_main_dir: String,
    current_file_rel: String,
    main_dir: String,
    archive: Option<&'s asar_core::ParsedAsar>,
    module_index: ArchiveModuleIndex,
    loaded_modules: HashMap<String, LoadedModuleInfo>,
    target_format_cache: HashMap<String, bool>,
    loading_modules: HashSet<String>,
    module_depth: usize,
    current_esm_exports: Option<ObjId>,
    global_obj: ObjId,
    envs: Vec<EnvNode>,
    slots: Vec<SlotState>,
    objects: Vec<ObjState>,
    fns: Vec<FnRetInfo>,
    bw_subclasses: Vec<BrowserWindowSubclassInfo>,
    local_classes: Vec<LocalClassInfo>,
    event_emitters: Vec<EventEmitterState>,
    generators: Vec<GeneratorInstance>,
    /// Stack of active function bodies being analyzed:
    /// `(start_obj_count, start_slot_count, local_ret_exprs, read_outer_slots, info)`.
    fn_ret_stack: Vec<(
        usize,
        usize,
        HashMap<SlotId, RetExpr>,
        Vec<SlotId>,
        FnRetInfo,
    )>,
    /// Outer-scope objects that escaped via `return` from a function/arrow (conservatively tainted
    /// if a non-readonly method call or member write later hits an unknown local-rooted receiver).
    escaped_outer_objs: Vec<ObjId>,
    /// Outer-scope binding slots returned by a function/arrow (for hoisted/reassigned escapes).
    returned_slots: Vec<SlotId>,
    /// `(preload, is_must)` windows constructed at top-level / module init.
    window_preloads: Vec<(PathLattice, bool)>,
    /// `(deferred_val, is_must)` windows constructed at top-level / module init.
    deferred_windows: Vec<(DeferredVal, bool)>,
    /// Root-reachable functions mapped to `is_must` (`true` if called/registered unconditionally).
    root_reachable_fns: HashMap<FnId, bool>,
    applied_escaped_fns: HashSet<FnId>,
    branch_depth: usize,
    deferred_depth: usize,
    saw_global_unresolvable: bool,
    cache_mutated: bool,
    /// True once ANY property write/delete/meta-mutation or non-readonly call touches a
    /// `Val::PathModule` / `Val::PathPosixModule` receiver (e.g. `p.join = customJoin`),
    /// invalidating native `path.join` / `path.resolve` folding across all call sites.
    path_module_mutated: bool,
    /// True once top-level module `__dirname` is reassigned (`__dirname = ...`).
    dirname_mutated: bool,
}

impl<'s> PreloadAnalyzer<'s> {
    fn new_in_archive(
        main_rel: &str,
        main_dir: &str,
        main_is_esm: bool,
        archive: Option<&'s asar_core::ParsedAsar>,
    ) -> Self {
        let mut module_index = ArchiveModuleIndex::new(true);
        if let Some(parsed) = archive {
            if let Ok(entries) = parsed.list_entries() {
                for entry in entries {
                    let lower = entry.relative_path.to_ascii_lowercase();
                    let is_pkg_json = lower == "package.json" || lower.ends_with("/package.json");
                    if entry.unpacked || entry.is_symlink {
                        let kind = if entry.unpacked {
                            "unpacked"
                        } else {
                            "symlink"
                        };
                        if is_pkg_json {
                            module_index.add_omitted_package_json(&entry.relative_path, kind);
                        }
                        module_index.add_omitted_path(&entry.relative_path, kind);
                        continue;
                    }
                    module_index.add_file(&entry.relative_path);
                    if is_pkg_json {
                        if let Ok(raw) = parsed.read_entry_utf8(&entry.relative_path) {
                            module_index.add_package_json(&entry.relative_path, &raw);
                        }
                    }
                }
            }
        }
        let root_env = EnvNode {
            parent: None,
            is_var_scope: true,
            bindings: HashMap::new(),
        };
        let mut global_state = ObjState::empty(None);
        global_state.finalize_fresh();
        let mut this = Self {
            entry_main_dir: main_dir.to_owned(),
            current_file_rel: main_rel.to_owned(),
            main_dir: main_dir.to_owned(),
            archive,
            module_index,
            loaded_modules: HashMap::new(),
            target_format_cache: HashMap::new(),
            loading_modules: HashSet::new(),
            module_depth: 0,
            current_esm_exports: None,
            global_obj: ObjId(0),
            envs: vec![root_env],
            slots: Vec::new(),
            objects: vec![global_state],
            fns: Vec::new(),
            bw_subclasses: Vec::new(),
            local_classes: Vec::new(),
            event_emitters: Vec::new(),
            generators: Vec::new(),
            fn_ret_stack: Vec::new(),
            escaped_outer_objs: Vec::new(),
            returned_slots: Vec::new(),
            window_preloads: Vec::new(),
            deferred_windows: Vec::new(),
            root_reachable_fns: HashMap::new(),
            applied_escaped_fns: HashSet::new(),
            branch_depth: 0,
            deferred_depth: 0,
            saw_global_unresolvable: false,
            cache_mutated: false,
            path_module_mutated: false,
            dirname_mutated: false,
        };
        if !main_is_esm {
            this.init_cjs_module_bindings(EnvId(0));
        }
        this
    }

    fn init_cjs_module_bindings(&mut self, mod_env: EnvId) -> (ObjId, ObjId) {
        let req_fn = Val::RequireFn(self.main_dir.clone());
        let mod_req_method = Val::ModuleRequireMethod(self.main_dir.clone());
        let mut exp_state = ObjState::empty(None);
        exp_state.finalize_fresh();
        let exports_obj = self.alloc_obj(exp_state);
        let mut mod_state = ObjState::empty(None);
        mod_state.module_dir = Some(self.main_dir.clone());
        mod_state.record_nested(&Val::Obj(exports_obj));
        mod_state
            .props
            .insert("exports".to_owned(), Val::Obj(exports_obj));
        mod_state.props.insert("require".to_owned(), mod_req_method);
        mod_state
            .props
            .insert("constructor".to_owned(), Val::NodeModuleModule);
        mod_state.finalize_fresh();
        let module_obj = self.alloc_obj(mod_state);
        let exp_slot = self.declare_binding(mod_env, "exports");
        self.slots[exp_slot.0].assign(Val::Obj(exports_obj), false);
        let mod_slot = self.declare_binding(mod_env, "module");
        self.slots[mod_slot.0].assign(Val::Obj(module_obj), false);
        let req_slot = self.declare_binding(mod_env, "require");
        self.slots[req_slot.0].assign(req_fn, false);
        (module_obj, exports_obj)
    }

    fn take_snapshot(&self) -> StateSnapshot {
        StateSnapshot {
            objects: self.objects.clone(),
            slots: self.slots.clone(),
            event_emitters: self.event_emitters.clone(),
            generators: self.generators.clone(),
            path_module_mutated: self.path_module_mutated,
            dirname_mutated: self.dirname_mutated,
            saw_global_unresolvable: self.saw_global_unresolvable,
            cache_mutated: self.cache_mutated,
        }
    }

    fn diff_and_restore_snapshot(&mut self, snap: StateSnapshot) -> StateEffect {
        let mut eff = StateEffect::default();
        if !snap.path_module_mutated && self.path_module_mutated {
            eff.path_module_mutated = true;
        }
        if !snap.dirname_mutated && self.dirname_mutated {
            eff.dirname_mutated = true;
        }
        if !snap.saw_global_unresolvable && self.saw_global_unresolvable {
            eff.saw_global_unresolvable = true;
        }
        if !snap.cache_mutated && self.cache_mutated {
            eff.cache_mutated = true;
        }
        for idx in 0..snap.objects.len() {
            let pre = &snap.objects[idx];
            let post = &self.objects[idx];
            let mut d = ObjDiff::default();
            let mut changed = false;
            if !pre.tainted && post.tainted {
                d.tainted = true;
                changed = true;
            } else {
                if pre.preload != post.preload || pre.ever_preload != post.ever_preload {
                    d.preload = Some((post.preload.clone(), post.ever_preload.clone()));
                    changed = true;
                }
                if pre.web_prefs != post.web_prefs || pre.ever_web_prefs != post.ever_web_prefs {
                    d.web_prefs = Some((post.web_prefs.clone(), post.ever_web_prefs.clone()));
                    changed = true;
                }
                for (k, post_v) in &post.props {
                    let pre_v = pre.props.get(k);
                    let post_ever = post
                        .ever_props
                        .get(k)
                        .cloned()
                        .unwrap_or_else(|| post_v.clone());
                    let pre_ever = pre.ever_props.get(k);
                    if pre_v != Some(post_v) || pre_ever != Some(&post_ever) {
                        d.props.push((k.clone(), post_v.clone(), post_ever));
                        changed = true;
                    }
                }
                for (k, post_ever) in &post.ever_props {
                    if !post.props.contains_key(k) && pre.ever_props.get(k) != Some(post_ever) {
                        d.props.push((k.clone(), Val::Unknown, post_ever.clone()));
                        changed = true;
                    }
                }
                for &nid in &post.nested_objs {
                    if !pre.nested_objs.contains(&nid) {
                        d.nested_objs.push(nid);
                        changed = true;
                    }
                }
            }
            if changed {
                eff.obj_changes.push((ObjId(idx), d));
            }
        }
        for idx in 0..snap.slots.len() {
            let pre = &snap.slots[idx];
            let post = &self.slots[idx];
            if pre.current != post.current || pre.ever != post.ever {
                eff.slot_changes
                    .push((SlotId(idx), post.current.clone(), post.ever.clone()));
            }
        }
        // Restore pre-existing objects & slots while keeping any newly allocated arena nodes intact
        // so `ObjId`s referenced inside `eff` remain valid!
        for (idx, pre_obj) in snap.objects.into_iter().enumerate() {
            self.objects[idx] = pre_obj;
        }
        for (idx, pre_slot) in snap.slots.into_iter().enumerate() {
            self.slots[idx] = pre_slot;
        }
        for (idx, pre_ee) in snap.event_emitters.into_iter().enumerate() {
            self.event_emitters[idx] = pre_ee;
        }
        for (idx, pre_gen) in snap.generators.into_iter().enumerate() {
            self.generators[idx] = pre_gen;
        }
        self.path_module_mutated = snap.path_module_mutated;
        self.dirname_mutated = snap.dirname_mutated;
        self.saw_global_unresolvable = snap.saw_global_unresolvable;
        self.cache_mutated = snap.cache_mutated;
        eff
    }

    fn apply_state_effect(&mut self, eff: &StateEffect) {
        if eff.path_module_mutated {
            self.path_module_mutated = true;
            self.invalidate_local_ret_exprs_all();
        }
        if eff.dirname_mutated {
            self.dirname_mutated = true;
            self.invalidate_local_ret_exprs_all();
        }
        if eff.saw_global_unresolvable || eff.cache_mutated {
            self.saw_global_unresolvable = true;
        }
        for (oid, d) in &eff.obj_changes {
            if d.tainted {
                self.taint_obj(*oid);
                continue;
            }
            self.invalidate_local_ret_exprs_for_objs(&[*oid]);
            let obj = &mut self.objects[oid.0];
            if let Some((cur_p, ever_p)) = &d.preload {
                obj.preload = obj.preload.join_strict(cur_p);
                obj.ever_preload = obj.ever_preload.join(ever_p);
            }
            if let Some((cur_w, ever_w)) = &d.web_prefs {
                obj.record_nested(cur_w);
                obj.record_nested(ever_w);
                obj.web_prefs = obj.web_prefs.join_branch(cur_w);
                obj.ever_web_prefs = obj.ever_web_prefs.join_weak(ever_w);
            }
            for (k, cur_v, ever_v) in &d.props {
                obj.record_nested(cur_v);
                obj.record_nested(ever_v);
                let merged = obj
                    .props
                    .get(k)
                    .map(|old| old.join_branch(cur_v))
                    .unwrap_or_else(|| Val::Absent.join_branch(cur_v));
                obj.props.insert(k.clone(), merged);
                let ever_merged = obj
                    .ever_props
                    .get(k)
                    .map(|old| old.join_weak(ever_v))
                    .unwrap_or_else(|| ever_v.clone());
                obj.ever_props.insert(k.clone(), ever_merged);
            }
            for &nid in &d.nested_objs {
                if !obj.nested_objs.contains(&nid) {
                    obj.nested_objs.push(nid);
                }
            }
        }
        for (sid, cur_v, ever_v) in &eff.slot_changes {
            self.slots[sid.0].assign(cur_v.clone(), true);
            self.slots[sid.0].ever = self.slots[sid.0].ever.join_weak(ever_v);
        }
    }

    fn record_window_preload(&mut self, preload: PathLattice) {
        let is_must = self.branch_depth == 0;
        if let Some((_, _, _, _, info)) = self.fn_ret_stack.last_mut() {
            info.window_preloads.push((preload, is_must));
        } else {
            self.window_preloads.push((preload, is_must));
        }
    }

    fn record_deferred_window(&mut self, snap: DeferredVal) {
        let is_must = self.branch_depth == 0;
        if let Some((_, _, _, _, info)) = self.fn_ret_stack.last_mut() {
            info.deferred_windows.push((snap, is_must));
        } else {
            self.deferred_windows.push((snap, is_must));
        }
    }

    fn mark_fn_reachable_id(&mut self, fid: FnId) {
        let is_must = self.branch_depth == 0;
        if let Some((_, _, _, _, info)) = self.fn_ret_stack.last_mut() {
            if let Some((_, existing_must)) = info.callees.iter_mut().find(|(id, _)| *id == fid) {
                *existing_must |= is_must;
            } else {
                info.callees.push((fid, is_must));
            }
        } else {
            let entry = self.root_reachable_fns.entry(fid).or_insert(false);
            *entry |= is_must;
        }
    }

    fn apply_param_pattern_effects(
        &mut self,
        effects: &[ParamPatternEffect],
        call_args: Option<&[Val]>,
        saw_spread: bool,
    ) {
        for pattern in effects {
            let mut value = Val::Unknown;
            if let (false, Some(args), Some(path)) = (saw_spread, call_args, &pattern.prop_path) {
                value = args.get(pattern.param_idx).cloned().unwrap_or(Val::Absent);
                for key in path {
                    value = match value {
                        Val::Obj(id) if !self.objects[id.0].tainted => {
                            self.eval_member_read(Val::Obj(id), Some(key))
                        }
                        _ => Val::Unknown,
                    };
                }
            }
            match pattern.effect {
                BindingEffect::Default(fid) if !is_definitely_defined(&value) => {
                    self.invoke_fn_effects(fid, None, false)
                }
                BindingEffect::Iterate => self.check_destructured_iterable(&value),
                _ => {}
            }
        }
    }

    fn invoke_param_default_effects(
        &mut self,
        fid: FnId,
        call_args: Option<&[Val]>,
        saw_spread: bool,
    ) {
        let info = self.fns[fid.0].clone();
        if !info.body_evaluated {
            for (idx, &has_def) in info.param_has_default.iter().enumerate() {
                if !has_def {
                    continue;
                }
                let triggered = match call_args {
                    None => true,
                    Some(args) => {
                        saw_spread || args.get(idx).is_none_or(|arg| !is_definitely_defined(arg))
                    }
                };
                if triggered {
                    self.saw_global_unresolvable = true;
                }
            }
            if info.param_has_pattern_effect.iter().any(|&b| b) {
                self.saw_global_unresolvable = true;
            }
            return;
        }
        for (idx, def_fid) in &info.param_default_fns {
            let triggered = match call_args {
                None => true,
                Some(args) => {
                    saw_spread || args.get(*idx).is_none_or(|arg| !is_definitely_defined(arg))
                }
            };
            if triggered {
                self.invoke_fn_effects(*def_fid, None, false);
            }
        }
        self.apply_param_pattern_effects(&info.param_pattern_effects, call_args, saw_spread);
    }

    fn invoke_fn_effects(&mut self, fid: FnId, call_args: Option<&[Val]>, saw_spread: bool) {
        self.mark_fn_reachable_id(fid);
        let info = self.fns[fid.0].clone();
        if !info.body_evaluated {
            if info.has_hoisted_body_mutation {
                self.saw_global_unresolvable = true;
            }
            self.invoke_param_default_effects(fid, call_args, saw_spread);
            return;
        }
        self.apply_state_effect(&info.body_effect);
        self.invoke_param_default_effects(fid, call_args, saw_spread);
    }

    fn mark_fn_escaped(&mut self, fid: FnId) {
        if self.fn_ret_stack.is_empty() && !self.applied_escaped_fns.insert(fid) {
            return;
        }
        // An external consumer can save or ignore the callback. Its effects contribute
        // possible windows, but its registration alone cannot prove a window exists.
        self.branch_depth += 1;
        self.invoke_fn_effects(fid, None, true);
        if self.fns[fid.0].is_generator {
            let segs = self.fns[fid.0].generator_segments.clone();
            for sfid in segs {
                self.mark_fn_escaped(sfid);
            }
        }
        self.branch_depth -= 1;
    }

    fn mark_val_fns_escaped(&mut self, val: &Val) {
        let mut fns_to_mark: Vec<FnId> = Vec::new();
        let mut visited_objs: HashSet<ObjId> = HashSet::new();
        let mut obj_stack: Vec<ObjId> = Vec::new();
        let mut opaque_iteration = false;
        let mut visit_val = |v: &Val, fns: &mut Vec<FnId>, objs: &mut Vec<ObjId>| match v {
            Val::Native(NativeApi::ArrayFrom) => opaque_iteration = true,
            Val::Fn(fid) | Val::Getter(fid) => {
                if !fns.contains(fid) {
                    fns.push(*fid);
                }
            }
            Val::GeneratorObj(gid) => {
                if let Some(inst) = self.generators.get(*gid) {
                    if !inst.done {
                        let gen_fid = inst.fid;
                        let segs = &self.fns[gen_fid.0].generator_segments;
                        if segs.is_empty() {
                            if !fns.contains(&gen_fid) {
                                fns.push(gen_fid);
                            }
                        } else {
                            for &sfid in segs.iter().skip(inst.next_count) {
                                if !fns.contains(&sfid) {
                                    fns.push(sfid);
                                }
                            }
                        }
                    }
                }
            }
            Val::EventEmitterObj(eid) => {
                let ee = &self.event_emitters[*eid];
                for list in ee.listeners.values() {
                    for &(fid, _) in list {
                        if !fns.contains(&fid) {
                            fns.push(fid);
                        }
                    }
                }
                for &(fid, _) in &ee.dynamic_listeners {
                    if !fns.contains(&fid) {
                        fns.push(fid);
                    }
                }
            }
            Val::Obj(id) => objs.push(*id),
            Val::MaybeObjs(ids) => objs.extend(ids.iter().copied()),
            Val::LocalClass(cid) => {
                for &fid in self.local_classes[*cid]
                    .static_methods
                    .values()
                    .chain(self.local_classes[*cid].static_getters.values())
                    .chain(self.local_classes[*cid].methods.values())
                    .chain(self.local_classes[*cid].instance_getters.values())
                    .chain(self.local_classes[*cid].instance_field_fns.iter())
                {
                    if !fns.contains(&fid) {
                        fns.push(fid);
                    }
                }
            }
            Val::BrowserWindowSubclass(sub_idx) => {
                for &fid in self.bw_subclasses[*sub_idx]
                    .static_methods
                    .values()
                    .chain(self.bw_subclasses[*sub_idx].static_getters.values())
                    .chain(self.bw_subclasses[*sub_idx].instance_field_fns.iter())
                {
                    if !fns.contains(&fid) {
                        fns.push(fid);
                    }
                }
            }
            _ => {}
        };
        visit_val(val, &mut fns_to_mark, &mut obj_stack);
        while let Some(oid) = obj_stack.pop() {
            if !visited_objs.insert(oid) {
                continue;
            }
            let obj = &self.objects[oid.0];
            if let Some(prototype) = obj.proto_parent {
                obj_stack.push(prototype);
            }
            for v in obj.props.values().chain(obj.ever_props.values()) {
                visit_val(v, &mut fns_to_mark, &mut obj_stack);
            }
            for &sid in obj.live_slots.values() {
                visit_val(&self.slots[sid.0].current, &mut fns_to_mark, &mut obj_stack);
                visit_val(&self.slots[sid.0].ever, &mut fns_to_mark, &mut obj_stack);
            }
            visit_val(&obj.web_prefs, &mut fns_to_mark, &mut obj_stack);
            visit_val(&obj.ever_web_prefs, &mut fns_to_mark, &mut obj_stack);
            for &kid in &obj.nested_objs {
                obj_stack.push(kid);
            }
        }
        // Outside modeled dispatch the consumer can forward Array.from to an arbitrary
        // iterator. The argument and its implicit callbacks are no longer visible here.
        self.saw_global_unresolvable |= opaque_iteration;
        for fid in fns_to_mark {
            self.mark_fn_escaped(fid);
        }
    }

    fn live_cjs_exports(&self, info: &LoadedModuleInfo) -> Val {
        if let Some(m_obj) = info.cjs_module_obj {
            if self.objects[m_obj.0].tainted {
                return Val::Unknown;
            }
            if let Some(exp) = self.objects[m_obj.0].props.get("exports") {
                return exp.clone();
            }
        }
        info.cjs_exports.clone()
    }

    fn esm_namespace_val_of(&mut self, info: &LoadedModuleInfo) -> Val {
        if info.is_esm {
            return Val::Obj(info.esm_exports_obj);
        }
        // Node.js CJS-to-ESM namespace interop: `ns.default` is ALWAYS `module.exports`
        // (even when `module.exports` itself defines a `.default` property), while non-"default"
        // own properties mirror `module.exports`!
        let cjs_exports = self.live_cjs_exports(info);
        let mut ns_state = ObjState::empty(None);
        if let Val::Obj(cjs_oid) = cjs_exports {
            let own_props = self.objects[cjs_oid.0].props.clone();
            for (k, v) in own_props {
                if k != "default" {
                    ns_state.record_nested(&v);
                    ns_state.props.insert(k, v);
                }
            }
            let own_wp = self.objects[cjs_oid.0].web_prefs.clone();
            if !matches!(own_wp, Val::Absent) {
                ns_state.record_nested(&own_wp);
                ns_state.web_prefs = own_wp;
            }
            let own_preload = self.objects[cjs_oid.0].preload.clone();
            if !matches!(own_preload, PathLattice::Absent) {
                ns_state.preload = own_preload;
            }
        }
        ns_state.record_nested(&cjs_exports);
        ns_state.props.insert("default".to_owned(), cjs_exports);
        ns_state.finalize_fresh();
        Val::Obj(self.alloc_obj(ns_state))
    }

    fn resolve_module_outcome(
        &self,
        from_dir: &str,
        raw_spec: &str,
        is_esm: bool,
    ) -> (ResolveOutcome, Option<String>) {
        if let Some(exact) = raw_spec.strip_prefix("__archive_abs__/") {
            if let Some(found) = self.module_index.lookup_exact(exact) {
                return (ResolveOutcome::Found(found), None);
            }
            return (ResolveOutcome::NotFound, None);
        }
        self.module_index
            .resolve_specifier_detailed(from_dir, raw_spec, is_esm)
    }

    fn load_archive_module_from(
        &mut self,
        from_dir: &str,
        raw_spec: &str,
        is_esm_loader: bool,
    ) -> Option<LoadedModuleInfo> {
        let Some(archive) = self.archive else {
            self.saw_global_unresolvable = true;
            return None;
        };
        let (outcome, url_suffix) = self.resolve_module_outcome(from_dir, raw_spec, is_esm_loader);
        let target_rel = match outcome {
            ResolveOutcome::Found(rel) => rel,
            ResolveOutcome::NodeBuiltin(_) => return None,
            ResolveOutcome::Omitted { .. } => {
                self.saw_global_unresolvable = true;
                return None;
            }
            ResolveOutcome::NotFound => {
                let must_exist_locally = raw_spec == "."
                    || raw_spec == ".."
                    || raw_spec.starts_with("./")
                    || raw_spec.starts_with("../")
                    || raw_spec.starts_with('#')
                    || raw_spec.starts_with("__archive_abs__/");
                if must_exist_locally {
                    self.saw_global_unresolvable = true;
                }
                return None;
            }
        };

        if target_rel.to_ascii_lowercase().ends_with(".json") {
            let cache_key =
                canonical_module_cache_key_for_format(&target_rel, url_suffix.as_deref(), false);
            if let Some(cached) = self.loaded_modules.get(&cache_key).cloned() {
                self.invoke_fn_effects(cached.init_fn_id, None, false);
                return Some(cached);
            }
            let empty_obj = self.alloc_obj(ObjState::empty(None));
            let init_fn_id = FnId(self.fns.len());
            self.fns.push(FnRetInfo {
                body_evaluated: true,
                ..FnRetInfo::default()
            });
            let info = LoadedModuleInfo {
                module_rel: target_rel,
                is_esm: false,
                cjs_exports: Val::Unknown,
                cjs_module_obj: None,
                esm_exports_obj: empty_obj,
                esm_export_slots: HashMap::new(),
                init_fn_id,
            };
            self.loaded_modules.insert(cache_key, info.clone());
            return Some(info);
        }

        // Fast path: if we already determined this target file's module format (CJS vs ESM),
        // compute its format-aware cache key first (CJS shares ONE singleton across all ESM
        // `?query`/`#hash` URLs and `require()`, while ESM keys by normalized `?query`/`#hash`).
        if let Some(&cached_is_esm) = self.target_format_cache.get(&target_rel) {
            let cache_key = canonical_module_cache_key_for_format(
                &target_rel,
                url_suffix.as_deref(),
                cached_is_esm,
            );
            if let Some(cached) = self.loaded_modules.get(&cache_key).cloned() {
                // Even on cache hit, link this module's `init_fn_id` to the current executing scope
                // so a module first seen inside a dormant uncalled function still becomes reachable
                // when later required/imported from executed code!
                self.invoke_fn_effects(cached.init_fn_id, None, false);
                return Some(cached);
            }
        }

        let Ok(src) = archive.read_entry_utf8(&target_rel) else {
            self.saw_global_unresolvable = true;
            return None;
        };
        let allocator = Allocator::default();
        let Some(program) = parse_js(&allocator, &src) else {
            self.saw_global_unresolvable = true;
            return None;
        };

        let target_is_esm = is_program_esm(&target_rel, &program, Some(archive));
        self.target_format_cache
            .insert(target_rel.clone(), target_is_esm);
        let cache_key = canonical_module_cache_key_for_format(
            &target_rel,
            url_suffix.as_deref(),
            target_is_esm,
        );

        if let Some(cached) = self.loaded_modules.get(&cache_key).cloned() {
            self.invoke_fn_effects(cached.init_fn_id, None, false);
            return Some(cached);
        }

        if self.module_depth >= 16 || !self.loading_modules.insert(cache_key.clone()) {
            self.saw_global_unresolvable = true;
            return None;
        }
        let caller_snap = self.take_snapshot();
        let saved_file_rel = std::mem::replace(&mut self.current_file_rel, target_rel.clone());
        let saved_main_dir = std::mem::replace(
            &mut self.main_dir,
            target_rel
                .rsplit_once('/')
                .map(|(d, _)| d.to_owned())
                .unwrap_or_default(),
        );
        let saved_dirname_mutated = std::mem::replace(&mut self.dirname_mutated, false);
        let saved_branch_depth = std::mem::replace(&mut self.branch_depth, 0);
        let saved_deferred_depth = std::mem::replace(&mut self.deferred_depth, 0);
        let mut esm_state = ObjState::empty(None);
        esm_state.finalize_fresh();
        let esm_obj = self.alloc_obj(esm_state);
        let saved_esm = self.current_esm_exports.replace(esm_obj);
        self.module_depth += 1;

        let mod_env = EnvId(self.envs.len());
        self.envs.push(EnvNode {
            parent: None,
            is_var_scope: true,
            bindings: HashMap::new(),
        });
        let cjs_module_obj = if !target_is_esm {
            Some(self.init_cjs_module_bindings(mod_env).0)
        } else {
            None
        };

        // Evaluate the module's top-level body inside its OWN synthetic `FnId` frame so any
        // `new BrowserWindow(...)` or nested `require`/`import` belongs to this module (NOT to an
        // enclosing dormant caller function!), while `caller_snap` (taken BEFORE allocating this
        // module's own `esm_obj` / `cjs_module_obj`) restores only pre-existing caller state!
        let start_obj_count = self.objects.len();
        let start_slot_count = self.slots.len();
        self.fn_ret_stack.push((
            start_obj_count,
            start_slot_count,
            HashMap::new(),
            Vec::new(),
            FnRetInfo::default(),
        ));
        self.eval_stmts(&program.body, mod_env);
        let mut init_info = self
            .fn_ret_stack
            .pop()
            .map(|(_, _, _, _, i)| i)
            .unwrap_or_default();
        init_info.body_effect = self.diff_and_restore_snapshot(caller_snap);
        init_info.body_evaluated = true;
        let init_fn_id = FnId(self.fns.len());
        self.fns.push(init_info);

        self.module_depth -= 1;
        self.current_esm_exports = saved_esm;
        self.deferred_depth = saved_deferred_depth;
        self.branch_depth = saved_branch_depth;
        self.dirname_mutated = saved_dirname_mutated;
        self.main_dir = saved_main_dir;
        self.current_file_rel = saved_file_rel;
        self.loading_modules.remove(&cache_key);

        let cjs_exports = cjs_module_obj
            .and_then(|m_obj| self.objects[m_obj.0].props.get("exports").cloned())
            .unwrap_or(Val::Unknown);
        let esm_export_slots = self.objects[esm_obj.0].live_slots.clone();
        let info = LoadedModuleInfo {
            module_rel: target_rel,
            is_esm: target_is_esm,
            cjs_exports,
            cjs_module_obj,
            esm_exports_obj: esm_obj,
            esm_export_slots,
            init_fn_id,
        };
        self.loaded_modules.insert(cache_key, info.clone());
        // Mark `init_fn_id` reachable from the current caller (either root or enclosing fn) and
        // apply its `body_effect` now!
        self.invoke_fn_effects(init_fn_id, None, false);
        Some(info)
    }

    fn eval_require_spec(&mut self, from_dir: &str, spec_opt: Option<String>) -> Val {
        let Some(mod_name) = spec_opt else {
            self.saw_global_unresolvable = true;
            return Val::Unknown;
        };
        if matches!(
            mod_name.as_str(),
            "path" | "node:path" | "path/win32" | "node:path/win32"
        ) {
            return if self.path_module_mutated {
                Val::Unknown
            } else {
                Val::PathModule
            };
        }
        if matches!(mod_name.as_str(), "path/posix" | "node:path/posix") {
            return if self.path_module_mutated {
                Val::Unknown
            } else {
                Val::PathPosixModule
            };
        }
        if mod_name == "electron" {
            return Val::ElectronModule;
        }
        if matches!(mod_name.as_str(), "module" | "node:module") {
            return Val::NodeModuleModule;
        }
        if matches!(mod_name.as_str(), "events" | "node:events") {
            return Val::EventEmitterCtor;
        }
        if is_node_builtin_specifier(&mod_name) {
            return Val::Unknown;
        }
        if let Some(info) = self.load_archive_module_from(from_dir, &mod_name, false) {
            if info.is_esm {
                if let Some(&slot) = self.objects[info.esm_exports_obj.0]
                    .live_slots
                    .get("module.exports")
                {
                    self.slots[slot.0].current.clone()
                } else if let Some(ov) = self.objects[info.esm_exports_obj.0]
                    .props
                    .get("module.exports")
                    .cloned()
                {
                    ov
                } else {
                    Val::Obj(info.esm_exports_obj)
                }
            } else {
                self.live_cjs_exports(&info)
            }
        } else {
            Val::Unknown
        }
    }

    fn is_weak_ctx(&self) -> bool {
        self.branch_depth > 0 || self.deferred_depth > 0
    }

    fn new_child_env(&mut self, parent: EnvId) -> EnvId {
        let id = EnvId(self.envs.len());
        self.envs.push(EnvNode {
            parent: Some(parent),
            is_var_scope: false,
            bindings: HashMap::new(),
        });
        id
    }

    fn new_fn_env(&mut self, parent: EnvId) -> EnvId {
        let id = EnvId(self.envs.len());
        self.envs.push(EnvNode {
            parent: Some(parent),
            is_var_scope: true,
            bindings: HashMap::new(),
        });
        id
    }

    fn var_env_of(&self, mut env: EnvId) -> EnvId {
        loop {
            if self.envs[env.0].is_var_scope {
                return env;
            }
            match self.envs[env.0].parent {
                Some(p) => env = p,
                None => return env,
            }
        }
    }

    fn hoist_var_decls_in_stmts(&mut self, stmts: &[Statement<'_>], var_env: EnvId) {
        for stmt in stmts {
            self.hoist_var_decls_in_stmt(stmt, var_env);
        }
    }

    fn hoist_var_decls_in_stmt(&mut self, stmt: &Statement<'_>, var_env: EnvId) {
        match stmt {
            Statement::VariableDeclaration(vd) if vd.kind == VariableDeclarationKind::Var => {
                for decl in &vd.declarations {
                    self.predeclare_bindings_in_pattern(&decl.id, var_env);
                }
            }
            Statement::ExportDeclaration(exp) => {
                if let Declaration::VariableDeclaration(vd) = &exp.declaration {
                    if vd.kind == VariableDeclarationKind::Var {
                        for decl in &vd.declarations {
                            self.predeclare_bindings_in_pattern(&decl.id, var_env);
                        }
                    }
                }
            }
            Statement::BlockStatement(b) => self.hoist_var_decls_in_stmts(&b.body, var_env),
            Statement::IfStatement(ifs) => {
                self.hoist_var_decls_in_stmt(&ifs.consequent, var_env);
                if let Some(alt) = &ifs.alternate {
                    self.hoist_var_decls_in_stmt(alt, var_env);
                }
            }
            Statement::SwitchStatement(sw) => {
                for case in &sw.cases {
                    self.hoist_var_decls_in_stmts(&case.consequent, var_env);
                }
            }
            Statement::ForStatement(f) => {
                if let Some(ForStatementInit::VariableDeclaration(vd)) = &f.init {
                    if vd.kind == VariableDeclarationKind::Var {
                        for decl in &vd.declarations {
                            self.predeclare_bindings_in_pattern(&decl.id, var_env);
                        }
                    }
                }
                self.hoist_var_decls_in_stmt(&f.body, var_env);
            }
            Statement::ForInStatement(f) => {
                if let ForStatementLeft::VariableDeclaration(vd) = &f.left {
                    if vd.kind == VariableDeclarationKind::Var {
                        for decl in &vd.declarations {
                            self.predeclare_bindings_in_pattern(&decl.id, var_env);
                        }
                    }
                }
                self.hoist_var_decls_in_stmt(&f.body, var_env);
            }
            Statement::ForOfStatement(f) => {
                if let ForStatementLeft::VariableDeclaration(vd) = &f.left {
                    if vd.kind == VariableDeclarationKind::Var {
                        for decl in &vd.declarations {
                            self.predeclare_bindings_in_pattern(&decl.id, var_env);
                        }
                    }
                }
                self.hoist_var_decls_in_stmt(&f.body, var_env);
            }
            Statement::WhileStatement(w) => self.hoist_var_decls_in_stmt(&w.body, var_env),
            Statement::DoWhileStatement(w) => self.hoist_var_decls_in_stmt(&w.body, var_env),
            Statement::TryStatement(t) => {
                self.hoist_var_decls_in_stmts(&t.block.body, var_env);
                if let Some(h) = &t.handler {
                    self.hoist_var_decls_in_stmts(&h.body.body, var_env);
                }
                if let Some(fin) = &t.finalizer {
                    self.hoist_var_decls_in_stmts(&fin.body, var_env);
                }
            }
            Statement::LabeledStatement(l) => self.hoist_var_decls_in_stmt(&l.body, var_env),
            Statement::WithStatement(w) => self.hoist_var_decls_in_stmt(&w.body, var_env),
            _ => {}
        }
    }

    fn declare_binding(&mut self, env: EnvId, name: &str) -> SlotId {
        if let Some(&existing) = self.envs[env.0].bindings.get(name) {
            return existing;
        }
        let slot = SlotId(self.slots.len());
        self.slots.push(SlotState::uninit());
        self.envs[env.0].bindings.insert(name.to_owned(), slot);
        slot
    }

    fn lookup_slot(&self, mut env: EnvId, name: &str) -> Option<SlotId> {
        loop {
            if let Some(&slot) = self.envs[env.0].bindings.get(name) {
                return Some(slot);
            }
            match self.envs[env.0].parent {
                Some(parent) => env = parent,
                None => return None,
            }
        }
    }

    fn is_unshadowed_global(&self, env: EnvId, expr: &Expression<'_>, name: &str) -> bool {
        matches!(unwrap_paren(expr), Expression::Identifier(id) if id.name.as_str() == name)
            && self.lookup_slot(env, name).is_none()
    }

    fn is_unshadowed_dirname(&self, expr: &Expression<'_>, env: EnvId) -> bool {
        !self.dirname_mutated && self.is_unshadowed_global(env, expr, "__dirname")
    }

    /// Invalidate EVERY active local `local_ret_exprs` entry whose current/ever object graph
    /// reaches any mutated `ObjId` — so mutating a wrapper object through a local alias
    /// (`const alias = box; alias.value = holder.value; return box;`), nested alias, `Object.assign`,
    /// `Reflect.set`, `delete`, or array method (`alias.push(...)`) NEVER leaves a stale snapshot
    /// on `box`!
    fn invalidate_local_ret_exprs_for_objs(&mut self, mutated_objs: &[ObjId]) {
        if self.fn_ret_stack.is_empty() || mutated_objs.is_empty() {
            return;
        }
        for frame_idx in 0..self.fn_ret_stack.len() {
            let candidates: Vec<SlotId> = self.fn_ret_stack[frame_idx]
                .2
                .iter()
                .filter_map(|(&slot, re)| {
                    (!matches!(re, RetExpr::Dynamic | RetExpr::Const(_) | RetExpr::Nullish))
                        .then_some(slot)
                })
                .collect();
            let mut to_invalidate = Vec::new();
            for slot in candidates {
                let mut roots = Vec::new();
                collect_val_objs(&self.slots[slot.0].current, &mut roots);
                collect_val_objs(&self.slots[slot.0].ever, &mut roots);
                let mut reachable = Vec::new();
                for root in roots {
                    self.collect_obj_descendants(root, true, &mut reachable);
                }
                if reachable.iter().any(|id| mutated_objs.contains(id)) {
                    to_invalidate.push(slot);
                }
            }
            for slot in to_invalidate {
                self.fn_ret_stack[frame_idx]
                    .2
                    .insert(slot, RetExpr::Dynamic);
            }
        }
    }

    fn invalidate_local_ret_exprs_all(&mut self) {
        for frame in &mut self.fn_ret_stack {
            for re in frame.2.values_mut() {
                if !matches!(re, RetExpr::Const(_) | RetExpr::Nullish) {
                    *re = RetExpr::Dynamic;
                }
            }
        }
    }

    fn alloc_obj(&mut self, state: ObjState) -> ObjId {
        let id = ObjId(self.objects.len());
        self.objects.push(state);
        id
    }

    fn taint_obj(&mut self, id: ObjId) {
        let mut stack = vec![id];
        let mut visited = HashSet::new();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur) {
                continue;
            }
            let children = {
                let obj = &mut self.objects[cur.0];
                obj.tainted = true;
                obj.preload = PathLattice::Unknown;
                obj.ever_preload = PathLattice::Unknown;
                let mut kids = obj.nested_objs.clone();
                collect_val_objs(&obj.web_prefs, &mut kids);
                collect_val_objs(&obj.ever_web_prefs, &mut kids);
                for v in obj.props.values() {
                    collect_val_objs(v, &mut kids);
                }
                for v in obj.ever_props.values() {
                    collect_val_objs(v, &mut kids);
                }
                obj.web_prefs = Val::Unknown;
                obj.ever_web_prefs = Val::Unknown;
                obj.props.clear();
                obj.ever_props.clear();
                kids
            };
            stack.extend(children);
        }
        let invalidated: Vec<ObjId> = visited.into_iter().collect();
        self.invalidate_local_ret_exprs_for_objs(&invalidated);
    }

    fn taint_val(&mut self, val: &Val) {
        match val {
            Val::Obj(id) => self.taint_obj(*id),
            Val::MaybeObjs(ids) => {
                for id in ids {
                    self.taint_obj(*id);
                }
            }
            Val::PathModule | Val::PathPosixModule => {
                self.path_module_mutated = true;
            }
            _ => {}
        }
    }

    fn record_escaped_outer_objs(&mut self, val: &Val, start_obj_count: usize) {
        let mut roots = Vec::new();
        collect_val_objs(val, &mut roots);
        for root in roots {
            let mut all = Vec::new();
            self.collect_obj_descendants(root, true, &mut all);
            for oid in all {
                if oid.0 < start_obj_count && !self.escaped_outer_objs.contains(&oid) {
                    self.escaped_outer_objs.push(oid);
                }
            }
        }
    }

    fn build_ret_expr(
        &self,
        expr: &Expression<'_>,
        env: EnvId,
        start_slot_count: usize,
        local_exprs: Option<&HashMap<SlotId, RetExpr>>,
        outer_slots: &mut Vec<SlotId>,
    ) -> RetExpr {
        match unwrap_paren(expr) {
            Expression::NullLiteral(_) => RetExpr::Nullish,
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::Void => RetExpr::Nullish,
            Expression::StringLiteral(s) => s
                .value
                .as_str()
                .map(|v| RetExpr::Const(Val::RawString(v.to_owned())))
                .unwrap_or(RetExpr::Dynamic),
            Expression::TemplateLiteral(t) => {
                if t.expressions.is_empty() && t.quasis.len() == 1 {
                    return t.quasis[0]
                        .value
                        .cooked
                        .as_ref()
                        .and_then(|c| c.as_str())
                        .map(|v| RetExpr::Const(Val::RawString(v.to_owned())))
                        .unwrap_or(RetExpr::Dynamic);
                }
                if t.expressions.len() == 1
                    && t.quasis.len() == 2
                    && self.is_unshadowed_dirname(&t.expressions[0], env)
                {
                    let prefix = t.quasis[0]
                        .value
                        .cooked
                        .as_ref()
                        .and_then(|c| c.as_str())
                        .unwrap_or("");
                    let suffix = t.quasis[1]
                        .value
                        .cooked
                        .as_ref()
                        .and_then(|c| c.as_str())
                        .unwrap_or("");
                    if prefix.is_empty() && (suffix.starts_with('/') || suffix.starts_with('\\')) {
                        if let Some(p) = normalize_archive_rel_path(&self.main_dir, suffix) {
                            return RetExpr::DirnamePath(p);
                        }
                    }
                }
                RetExpr::Dynamic
            }
            Expression::BinaryExpression(b) if b.operator == BinaryOperator::Addition => {
                if self.is_unshadowed_dirname(&b.left, env) {
                    if let Some(rhs) = static_string_expr(&b.right) {
                        if rhs.starts_with('/') || rhs.starts_with('\\') {
                            if let Some(p) = normalize_archive_rel_path(&self.main_dir, &rhs) {
                                return RetExpr::DirnamePath(p);
                            }
                        }
                    }
                }
                RetExpr::Dynamic
            }
            Expression::NewExpression(n) => {
                if self.is_unshadowed_global(env, &n.callee, "URL") && n.arguments.len() == 2 {
                    if let (Some(a0), Some(a1)) = (
                        n.arguments[0].as_expression(),
                        n.arguments[1].as_expression(),
                    ) {
                        if expr_is_import_meta_url(a1) {
                            if let Some(rel) = static_string_expr(a0) {
                                if let Some(p) = normalize_archive_rel_path(&self.main_dir, &rel) {
                                    return RetExpr::Const(Val::KnownPath(p));
                                }
                            }
                        }
                    }
                }
                RetExpr::Dynamic
            }
            Expression::ObjectExpression(obj_expr) => {
                let mut items = Vec::new();
                let mut has_dynamic = false;
                for prop_kind in &obj_expr.properties {
                    match prop_kind {
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            let sp_re = self.build_ret_expr(
                                &sp.argument,
                                env,
                                start_slot_count,
                                local_exprs,
                                outer_slots,
                            );
                            items.push(RetObjItem::Spread(sp_re));
                        }
                        ObjectPropertyKind::ObjectProperty(prop) => {
                            let key_name = prop
                                .key
                                .static_name()
                                .and_then(|n| n.as_str().map(str::to_owned))
                                .or_else(|| prop.key.as_expression().and_then(static_string_expr));
                            if prop.kind != PropertyKind::Init
                                || matches!(key_name.as_deref(), Some("__proto__") | None)
                            {
                                has_dynamic = true;
                                let _ = self.build_ret_expr(
                                    &prop.value,
                                    env,
                                    start_slot_count,
                                    local_exprs,
                                    outer_slots,
                                );
                                continue;
                            }
                            let val_re = self.build_ret_expr(
                                &prop.value,
                                env,
                                start_slot_count,
                                local_exprs,
                                outer_slots,
                            );
                            items.push(RetObjItem::Prop(key_name.unwrap(), val_re));
                        }
                    }
                }
                RetExpr::Object { items, has_dynamic }
            }
            Expression::ArrayExpression(arr) => {
                let mut elems = Vec::new();
                let mut has_spread = false;
                for elem in &arr.elements {
                    match elem {
                        ArrayExpressionElement::SpreadElement(sp) => {
                            has_spread = true;
                            let sp_re = self.build_ret_expr(
                                &sp.argument,
                                env,
                                start_slot_count,
                                local_exprs,
                                outer_slots,
                            );
                            elems.push(sp_re);
                        }
                        ArrayExpressionElement::Elision(_) => {
                            elems.push(RetExpr::Nullish);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                elems.push(self.build_ret_expr(
                                    e,
                                    env,
                                    start_slot_count,
                                    local_exprs,
                                    outer_slots,
                                ));
                            }
                        }
                    }
                }
                RetExpr::Array { elems, has_spread }
            }
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if let Some(slot) = self.lookup_slot(env, name) {
                    if slot.0 < start_slot_count {
                        if !outer_slots.contains(&slot) {
                            outer_slots.push(slot);
                        }
                        RetExpr::Slot(slot)
                    } else if let Some(local) = local_exprs.and_then(|m| m.get(&slot)) {
                        self.collect_ret_expr_slots(local, outer_slots);
                        local.clone()
                    } else {
                        RetExpr::Dynamic
                    }
                } else if name == "undefined" {
                    RetExpr::Nullish
                } else if name == "path" {
                    RetExpr::GlobalPath
                } else {
                    RetExpr::Dynamic
                }
            }
            Expression::StaticMemberExpression(m) => {
                let base =
                    self.build_ret_expr(&m.object, env, start_slot_count, local_exprs, outer_slots);
                RetExpr::Prop {
                    base: Box::new(base),
                    prop: Some(m.property.name.as_str().to_owned()),
                    optional: m.optional,
                }
            }
            Expression::ComputedMemberExpression(m) => {
                let base =
                    self.build_ret_expr(&m.object, env, start_slot_count, local_exprs, outer_slots);
                RetExpr::Prop {
                    base: Box::new(base),
                    prop: static_string_expr(&m.expression),
                    optional: m.optional,
                }
            }
            Expression::PrivateFieldExpression(m) => {
                let base =
                    self.build_ret_expr(&m.object, env, start_slot_count, local_exprs, outer_slots);
                RetExpr::Prop {
                    base: Box::new(base),
                    prop: None,
                    optional: m.optional,
                }
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => {
                    let base = self.build_ret_expr(
                        &m.object,
                        env,
                        start_slot_count,
                        local_exprs,
                        outer_slots,
                    );
                    RetExpr::Prop {
                        base: Box::new(base),
                        prop: Some(m.property.name.as_str().to_owned()),
                        optional: m.optional,
                    }
                }
                ChainElement::ComputedMemberExpression(m) => {
                    let base = self.build_ret_expr(
                        &m.object,
                        env,
                        start_slot_count,
                        local_exprs,
                        outer_slots,
                    );
                    RetExpr::Prop {
                        base: Box::new(base),
                        prop: static_string_expr(&m.expression),
                        optional: m.optional,
                    }
                }
                ChainElement::PrivateFieldExpression(m) => {
                    let base = self.build_ret_expr(
                        &m.object,
                        env,
                        start_slot_count,
                        local_exprs,
                        outer_slots,
                    );
                    RetExpr::Prop {
                        base: Box::new(base),
                        prop: None,
                        optional: m.optional,
                    }
                }
                ChainElement::CallExpression(call) => {
                    let callee = self.build_ret_expr(
                        &call.callee,
                        env,
                        start_slot_count,
                        local_exprs,
                        outer_slots,
                    );
                    RetExpr::Call {
                        callee: Box::new(callee),
                    }
                }
                ChainElement::TSNonNullExpression(t) => self.build_ret_expr(
                    &t.expression,
                    env,
                    start_slot_count,
                    local_exprs,
                    outer_slots,
                ),
            },
            Expression::CallExpression(call) => {
                if self.is_unshadowed_global(env, unwrap_paren(&call.callee), "require") {
                    if let Some(mod_name) = call
                        .arguments
                        .first()
                        .and_then(|a| a.as_expression())
                        .and_then(static_string_expr)
                    {
                        if matches!(mod_name.as_str(), "path" | "node:path") {
                            return RetExpr::GlobalPath;
                        }
                    }
                }
                if let Some((recv, Some(method))) = member_prop_name(&call.callee) {
                    if matches!(method.as_str(), "join" | "resolve") && !call.arguments.is_empty() {
                        let mut iter = call.arguments.iter();
                        if let Some(first_expr) = iter.next().and_then(|a| a.as_expression()) {
                            if self.is_unshadowed_dirname(first_expr, env) {
                                let mut parts = Vec::new();
                                let mut ok = true;
                                for arg in iter {
                                    if let Some(s) =
                                        arg.as_expression().and_then(static_string_expr)
                                    {
                                        if method == "resolve" && is_absolute_path_segment(&s) {
                                            ok = false;
                                            break;
                                        }
                                        parts.push(s);
                                    } else {
                                        ok = false;
                                        break;
                                    }
                                }
                                if ok && !parts.is_empty() {
                                    let has_backslash = parts.iter().any(|s| s.contains('\\'));
                                    let joined = parts.join("/");
                                    if let Some(p) =
                                        normalize_archive_rel_path(&self.main_dir, &joined)
                                    {
                                        let recv_re = self.build_ret_expr(
                                            recv,
                                            env,
                                            start_slot_count,
                                            local_exprs,
                                            outer_slots,
                                        );
                                        if !matches!(recv_re, RetExpr::Dynamic) {
                                            return RetExpr::PathCall {
                                                recv: Box::new(recv_re),
                                                resolved_path: p,
                                                has_backslash,
                                            };
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                let callee = self.build_ret_expr(
                    &call.callee,
                    env,
                    start_slot_count,
                    local_exprs,
                    outer_slots,
                );
                RetExpr::Call {
                    callee: Box::new(callee),
                }
            }
            Expression::ConditionalExpression(c) => {
                let a = self.build_ret_expr(
                    &c.consequent,
                    env,
                    start_slot_count,
                    local_exprs,
                    outer_slots,
                );
                let b = self.build_ret_expr(
                    &c.alternate,
                    env,
                    start_slot_count,
                    local_exprs,
                    outer_slots,
                );
                RetExpr::Branch(Box::new(a), Box::new(b))
            }
            Expression::LogicalExpression(l) => {
                let a =
                    self.build_ret_expr(&l.left, env, start_slot_count, local_exprs, outer_slots);
                let b =
                    self.build_ret_expr(&l.right, env, start_slot_count, local_exprs, outer_slots);
                RetExpr::Branch(Box::new(a), Box::new(b))
            }
            Expression::SequenceExpression(s) => s
                .expressions
                .last()
                .map(|last| {
                    self.build_ret_expr(last, env, start_slot_count, local_exprs, outer_slots)
                })
                .unwrap_or(RetExpr::Dynamic),
            Expression::AwaitExpression(a) => {
                self.build_ret_expr(&a.argument, env, start_slot_count, local_exprs, outer_slots)
            }
            _ => RetExpr::Dynamic,
        }
    }

    fn collect_ret_expr_slots(&self, re: &RetExpr, out: &mut Vec<SlotId>) {
        match re {
            RetExpr::Slot(s) => {
                if !out.contains(s) {
                    out.push(*s);
                }
            }
            RetExpr::Prop { base, .. } => self.collect_ret_expr_slots(base, out),
            RetExpr::Call { callee } => self.collect_ret_expr_slots(callee, out),
            RetExpr::Branch(a, b) => {
                self.collect_ret_expr_slots(a, out);
                self.collect_ret_expr_slots(b, out);
            }
            RetExpr::Object { items, .. } => {
                for item in items {
                    match item {
                        RetObjItem::Prop(_, v) | RetObjItem::Spread(v) => {
                            self.collect_ret_expr_slots(v, out);
                        }
                    }
                }
            }
            RetExpr::Array { elems, .. } => {
                for el in elems {
                    self.collect_ret_expr_slots(el, out);
                }
            }
            RetExpr::PathCall { recv, .. } => self.collect_ret_expr_slots(recv, out),
            RetExpr::Nullish
            | RetExpr::Const(_)
            | RetExpr::GlobalPath
            | RetExpr::DirnamePath(_)
            | RetExpr::Dynamic => {}
        }
    }

    fn record_local_slot_expr(
        &mut self,
        slot: SlotId,
        expr: &Expression<'_>,
        val: &Val,
        env: EnvId,
    ) {
        let Some(&(_, start_slot_count, _, _, _)) = self.fn_ret_stack.last() else {
            return;
        };
        if slot.0 < start_slot_count {
            return;
        }
        let mut outer_slots = Vec::new();
        let sym = {
            let local_map = &self.fn_ret_stack.last().unwrap().2;
            self.build_ret_expr(
                expr,
                env,
                start_slot_count,
                Some(local_map),
                &mut outer_slots,
            )
        };
        for &os in &outer_slots {
            if !self.returned_slots.contains(&os) {
                self.returned_slots.push(os);
            }
        }
        // NEVER freeze `Val::Obj(_)` or `Val::Nullish` into `RetExpr::Const`; object/array
        // literals are modeled symbolically by `RetExpr::Object`/`RetExpr::Array` and evaluated
        // LIVE at call time!
        let effective = match sym {
            RetExpr::Dynamic => match val {
                Val::Fn(fid) => RetExpr::Const(Val::Fn(*fid)),
                Val::KnownPath(p) => RetExpr::PathCall {
                    recv: Box::new(RetExpr::GlobalPath),
                    resolved_path: p.clone(),
                    has_backslash: false,
                },
                Val::RawString(s) => RetExpr::Const(Val::RawString(s.clone())),
                Val::PathModule => RetExpr::GlobalPath,
                _ => RetExpr::Dynamic,
            },
            other => other,
        };
        let weak = self.branch_depth > 0;
        if let Some((_, _, local_map, _, _)) = self.fn_ret_stack.last_mut() {
            if weak {
                let merged = local_map
                    .get(&slot)
                    .cloned()
                    .map(|prev| RetExpr::Branch(Box::new(prev), Box::new(effective.clone())))
                    .unwrap_or(effective);
                local_map.insert(slot, merged);
            } else {
                local_map.insert(slot, effective);
            }
        }
    }

    fn record_return_expr(&mut self, arg: &Expression<'_>, val: Val, env: EnvId) {
        let Some(&(start_obj_count, start_slot_count, _, _, _)) = self.fn_ret_stack.last() else {
            return;
        };
        self.record_escaped_outer_objs(&val, start_obj_count);
        let mut outer_slots = Vec::new();
        let sym = {
            let local_map = &self.fn_ret_stack.last().unwrap().2;
            self.build_ret_expr(
                arg,
                env,
                start_slot_count,
                Some(local_map),
                &mut outer_slots,
            )
        };
        // Only preserve immutable definition-time primitives/functions (`Fn`/`KnownPath`/
        // `RawString`). NEVER freeze a fresh `ObjId` (whose fields may capture mutable state like
        // `{ value: holder.value }` or `[holder.value]`) or a stale `Val::Nullish`!
        let ret_expr = match sym {
            RetExpr::Dynamic => match &val {
                Val::Fn(fid) => RetExpr::Const(Val::Fn(*fid)),
                Val::KnownPath(p) => RetExpr::PathCall {
                    recv: Box::new(RetExpr::GlobalPath),
                    resolved_path: p.clone(),
                    has_backslash: false,
                },
                Val::RawString(s) => RetExpr::Const(Val::RawString(s.clone())),
                _ => RetExpr::Dynamic,
            },
            other => other,
        };
        // If a function returns a dynamic/unmodeled value (e.g. a mutated local object
        // `const box = {}; box.value = holder.value; return box;` or `Object.assign({}, holder)`),
        // conservatively register every outer slot read in this function body as potentially
        // escaping through the return value!
        if matches!(ret_expr, RetExpr::Dynamic) {
            let body_outer = self.fn_ret_stack.last().unwrap().3.clone();
            for slot in body_outer {
                if !outer_slots.contains(&slot) {
                    outer_slots.push(slot);
                }
            }
        }
        for &slot in &outer_slots {
            if !self.returned_slots.contains(&slot) {
                self.returned_slots.push(slot);
            }
        }
        let weak = self.branch_depth > 0;
        if let Some((_, _, _, _, info)) = self.fn_ret_stack.last_mut() {
            info.has_return = true;
            info.ret_exprs.push((ret_expr, weak));
            for slot in outer_slots {
                if !info.ret_slots.contains(&slot) {
                    info.ret_slots.push(slot);
                }
            }
        }
    }

    fn eval_ret_expr(&mut self, re: &RetExpr, visited: &mut HashSet<FnId>) -> Val {
        match re {
            RetExpr::Nullish => Val::Nullish,
            RetExpr::Const(v) => v.clone(),
            RetExpr::Slot(slot) => {
                let sv = &self.slots[slot.0].current;
                if matches!(sv, Val::Absent) {
                    Val::Unknown
                } else {
                    sv.clone()
                }
            }
            RetExpr::Prop {
                base,
                prop,
                optional,
            } => {
                let bv = self.eval_ret_expr(base, visited);
                if *optional && is_nullish(&bv) {
                    return Val::Nullish;
                }
                let mut v = self.eval_member_read(bv.clone(), prop.as_deref());
                if matches!(v, Val::Absent) {
                    v = Val::Unknown;
                }
                if *optional && !is_definitely_non_nullish(&bv) {
                    v = v.join_branch(&Val::Nullish);
                }
                v
            }
            RetExpr::Call { callee } => {
                let cv = self.eval_ret_expr(callee, visited);
                match cv {
                    Val::Fn(fid) => self.resolve_fn_return(fid, visited),
                    _ => Val::Unknown,
                }
            }
            RetExpr::Branch(a, b) => {
                let va = self.eval_ret_expr(a, visited);
                let vb = self.eval_ret_expr(b, visited);
                va.join_branch(&vb)
            }
            RetExpr::Object { items, has_dynamic } => {
                let mut state = ObjState::empty(None);
                for item in items {
                    match item {
                        RetObjItem::Spread(sp_re) => {
                            let sv = self.eval_ret_expr(sp_re, visited);
                            match sv {
                                Val::Obj(src_id) => {
                                    let src_tainted = self.objects[src_id.0].tainted;
                                    let src_preload = self.resolve_obj_own_preload(src_id, false);
                                    let src_wp = self.resolve_obj_own_web_prefs(src_id, false);
                                    let src_props = self.objects[src_id.0].props.clone();
                                    if src_tainted {
                                        state.tainted = true;
                                        state.preload = PathLattice::Unknown;
                                        state.web_prefs = Val::Unknown;
                                    } else {
                                        if !matches!(src_preload, PathLattice::Absent) {
                                            state.preload = src_preload;
                                        }
                                        if !matches!(src_wp, Val::Absent) {
                                            state.record_nested(&src_wp);
                                            state.web_prefs = src_wp;
                                        }
                                        for (k, v) in src_props {
                                            state.record_nested(&v);
                                            state.props.insert(k, v);
                                        }
                                    }
                                }
                                Val::Absent | Val::Nullish => {}
                                Val::MaybeObjs(ids) => {
                                    state.tainted = true;
                                    state.preload = PathLattice::Unknown;
                                    state.web_prefs = Val::Unknown;
                                    for src_id in ids {
                                        let mut kids = Vec::new();
                                        self.collect_obj_descendants(src_id, false, &mut kids);
                                        for kid in kids {
                                            state.record_nested(&Val::Obj(kid));
                                        }
                                    }
                                }
                                _ => {
                                    state.tainted = true;
                                    state.preload = PathLattice::Unknown;
                                    state.web_prefs = Val::Unknown;
                                }
                            }
                        }
                        RetObjItem::Prop(key, val_re) => {
                            let val = self.eval_ret_expr(val_re, visited);
                            match key.as_str() {
                                "preload" => {
                                    state.preload = match val {
                                        Val::KnownPath(p) => PathLattice::Known(p),
                                        Val::RawString(raw) if !is_absolute_path_segment(&raw) => {
                                            normalize_archive_rel_path(&self.main_dir, &raw)
                                                .map(PathLattice::Known)
                                                .unwrap_or(PathLattice::Unknown)
                                        }
                                        _ => PathLattice::Unknown,
                                    };
                                }
                                "webPreferences" => {
                                    state.record_nested(&val);
                                    state.web_prefs = val;
                                }
                                _ => {
                                    state.record_nested(&val);
                                    state.props.insert(key.clone(), val);
                                }
                            }
                        }
                    }
                }
                if *has_dynamic {
                    state.tainted = true;
                    state.preload = PathLattice::Unknown;
                    state.web_prefs = Val::Unknown;
                }
                state.finalize_fresh();
                Val::Obj(self.alloc_obj(state))
            }
            RetExpr::Array { elems, has_spread } => {
                let mut state = ObjState::empty(None);
                state.array_len = Some(elems.len());
                for (idx, el_re) in elems.iter().enumerate() {
                    let v = self.eval_ret_expr(el_re, visited);
                    state.record_nested(&v);
                    if !*has_spread {
                        state.props.insert(idx.to_string(), v);
                    }
                }
                if *has_spread {
                    state.tainted = true;
                }
                state.finalize_fresh();
                Val::Obj(self.alloc_obj(state))
            }
            RetExpr::GlobalPath => {
                if self.path_module_mutated {
                    Val::Unknown
                } else {
                    Val::PathModule
                }
            }
            RetExpr::PathCall {
                recv,
                resolved_path,
                has_backslash,
            } => {
                if self.path_module_mutated || self.dirname_mutated {
                    Val::Unknown
                } else {
                    match self.eval_ret_expr(recv, visited) {
                        Val::PathModule => Val::KnownPath(resolved_path.clone()),
                        Val::PathPosixModule if !*has_backslash => {
                            Val::KnownPath(resolved_path.clone())
                        }
                        _ => Val::Unknown,
                    }
                }
            }
            RetExpr::DirnamePath(p) => {
                if self.dirname_mutated {
                    Val::Unknown
                } else {
                    Val::KnownPath(p.clone())
                }
            }
            RetExpr::Dynamic => Val::Unknown,
        }
    }

    fn resolve_fn_return(&mut self, fn_id: FnId, visited: &mut HashSet<FnId>) -> Val {
        if !visited.insert(fn_id) {
            return Val::Unknown;
        }
        let info = self.fns[fn_id.0].clone();
        let mut acc = Val::Absent;
        for (re, is_weak) in &info.ret_exprs {
            let v = self.eval_ret_expr(re, visited);
            acc = if *is_weak {
                if matches!(acc, Val::Absent) {
                    v.join_branch(&Val::Nullish)
                } else {
                    acc.join_branch(&v)
                }
            } else {
                acc.join_weak(&v)
            };
        }
        if !info.body_evaluated && info.has_complex_hoisted_return {
            acc = acc.join_branch(&Val::Unknown);
        }
        if matches!(acc, Val::Absent) {
            Val::Unknown
        } else {
            acc
        }
    }

    fn taint_escaped_outer_objs(&mut self) {
        let objs = self.escaped_outer_objs.clone();
        for oid in objs {
            self.taint_obj(oid);
        }
        let slots = self.returned_slots.clone();
        for slot in slots {
            let cur = self.slots[slot.0].current.clone();
            let ever = self.slots[slot.0].ever.clone();
            self.taint_val(&cur);
            self.taint_val(&ever);
        }
    }

    /// True ONLY when an expression's root base is an undeclared global identifier (such as
    /// `app.whenReady().then(...)` or `ipcMain.handle(...)`), distinguishing external Electron/Node
    /// globals from locally-bound helper factories/containers (such as `getReg()`, `fns[i]()`, etc.).
    fn expr_is_unresolved_global_chain(&self, expr: &Expression<'_>, env: EnvId) -> bool {
        match unwrap_paren(expr) {
            Expression::Identifier(id) => self.lookup_slot(env, id.name.as_str()).is_none(),
            Expression::StaticMemberExpression(m) => {
                self.expr_is_unresolved_global_chain(&m.object, env)
            }
            Expression::ComputedMemberExpression(m) => {
                self.expr_is_unresolved_global_chain(&m.object, env)
            }
            Expression::PrivateFieldExpression(m) => {
                self.expr_is_unresolved_global_chain(&m.object, env)
            }
            Expression::CallExpression(c) => self.expr_is_unresolved_global_chain(&c.callee, env),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => {
                    self.expr_is_unresolved_global_chain(&m.object, env)
                }
                ChainElement::ComputedMemberExpression(m) => {
                    self.expr_is_unresolved_global_chain(&m.object, env)
                }
                ChainElement::PrivateFieldExpression(m) => {
                    self.expr_is_unresolved_global_chain(&m.object, env)
                }
                ChainElement::CallExpression(call) => {
                    self.expr_is_unresolved_global_chain(&call.callee, env)
                }
                ChainElement::TSNonNullExpression(t) => {
                    self.expr_is_unresolved_global_chain(&t.expression, env)
                }
            },
            _ => false,
        }
    }

    fn predeclare_hoisted_local_names(&mut self, stmts: &[Statement<'_>], env: EnvId) {
        if self.envs[env.0].is_var_scope {
            self.hoist_var_decls_in_stmts(stmts, env);
        }
        for stmt in stmts {
            match stmt {
                Statement::VariableDeclaration(vd) => {
                    let target_env = if vd.kind == VariableDeclarationKind::Var {
                        self.var_env_of(env)
                    } else {
                        env
                    };
                    for decl in &vd.declarations {
                        self.predeclare_bindings_in_pattern(&decl.id, target_env);
                    }
                }
                Statement::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        self.declare_binding(env, id.name.as_str());
                    }
                }
                Statement::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        self.declare_binding(env, id.name.as_str());
                    }
                }
                _ => {}
            }
        }
    }

    fn collect_hoisted_return_info(
        &mut self,
        stmts: &[Statement<'_>],
        env: EnvId,
        start_slot_count: usize,
        in_branch: bool,
        ret_exprs: &mut Vec<(RetExpr, bool)>,
        ret_slots: &mut Vec<SlotId>,
        has_complex: &mut bool,
    ) {
        self.predeclare_hoisted_local_names(stmts, env);
        for stmt in stmts {
            match stmt {
                Statement::ReturnStatement(r) => {
                    if let Some(arg) = &r.argument {
                        let re = self.build_ret_expr(arg, env, start_slot_count, None, ret_slots);
                        if matches!(re, RetExpr::Dynamic) {
                            *has_complex = true;
                        }
                        ret_exprs.push((re, in_branch));
                    } else {
                        ret_exprs.push((RetExpr::Nullish, in_branch));
                    }
                }
                Statement::BlockStatement(b) => {
                    let child = self.new_child_env(env);
                    self.collect_hoisted_return_info(
                        &b.body,
                        child,
                        start_slot_count,
                        in_branch,
                        ret_exprs,
                        ret_slots,
                        has_complex,
                    );
                }
                Statement::IfStatement(ifs) => {
                    self.collect_hoisted_return_info(
                        std::slice::from_ref(&ifs.consequent),
                        env,
                        start_slot_count,
                        true,
                        ret_exprs,
                        ret_slots,
                        has_complex,
                    );
                    if let Some(alt) = &ifs.alternate {
                        self.collect_hoisted_return_info(
                            std::slice::from_ref(alt),
                            env,
                            start_slot_count,
                            true,
                            ret_exprs,
                            ret_slots,
                            has_complex,
                        );
                    }
                }
                Statement::SwitchStatement(sw) => {
                    let child = self.new_child_env(env);
                    for case in &sw.cases {
                        self.collect_hoisted_return_info(
                            &case.consequent,
                            child,
                            start_slot_count,
                            true,
                            ret_exprs,
                            ret_slots,
                            has_complex,
                        );
                    }
                }
                Statement::ForStatement(f) => {
                    let child = self.new_child_env(env);
                    if let Some(ForStatementInit::VariableDeclaration(vd)) = &f.init {
                        let target_env = if vd.kind == VariableDeclarationKind::Var {
                            self.var_env_of(child)
                        } else {
                            child
                        };
                        for decl in &vd.declarations {
                            self.predeclare_bindings_in_pattern(&decl.id, target_env);
                        }
                    }
                    self.collect_hoisted_return_info(
                        std::slice::from_ref(&f.body),
                        child,
                        start_slot_count,
                        true,
                        ret_exprs,
                        ret_slots,
                        has_complex,
                    );
                }
                Statement::ForInStatement(f) => {
                    let child = self.new_child_env(env);
                    if let ForStatementLeft::VariableDeclaration(vd) = &f.left {
                        let target_env = if vd.kind == VariableDeclarationKind::Var {
                            self.var_env_of(child)
                        } else {
                            child
                        };
                        for decl in &vd.declarations {
                            self.predeclare_bindings_in_pattern(&decl.id, target_env);
                        }
                    }
                    self.collect_hoisted_return_info(
                        std::slice::from_ref(&f.body),
                        child,
                        start_slot_count,
                        true,
                        ret_exprs,
                        ret_slots,
                        has_complex,
                    );
                }
                Statement::ForOfStatement(f) => {
                    let child = self.new_child_env(env);
                    if let ForStatementLeft::VariableDeclaration(vd) = &f.left {
                        let target_env = if vd.kind == VariableDeclarationKind::Var {
                            self.var_env_of(child)
                        } else {
                            child
                        };
                        for decl in &vd.declarations {
                            self.predeclare_bindings_in_pattern(&decl.id, target_env);
                        }
                    }
                    self.collect_hoisted_return_info(
                        std::slice::from_ref(&f.body),
                        child,
                        start_slot_count,
                        true,
                        ret_exprs,
                        ret_slots,
                        has_complex,
                    );
                }
                Statement::WhileStatement(w) => self.collect_hoisted_return_info(
                    std::slice::from_ref(&w.body),
                    env,
                    start_slot_count,
                    true,
                    ret_exprs,
                    ret_slots,
                    has_complex,
                ),
                Statement::DoWhileStatement(w) => self.collect_hoisted_return_info(
                    std::slice::from_ref(&w.body),
                    env,
                    start_slot_count,
                    true,
                    ret_exprs,
                    ret_slots,
                    has_complex,
                ),
                Statement::TryStatement(t) => {
                    let try_env = self.new_child_env(env);
                    self.collect_hoisted_return_info(
                        &t.block.body,
                        try_env,
                        start_slot_count,
                        true,
                        ret_exprs,
                        ret_slots,
                        has_complex,
                    );
                    if let Some(h) = &t.handler {
                        let catch_env = self.new_child_env(env);
                        if let Some(param) = &h.param {
                            self.predeclare_bindings_in_pattern(&param.pattern, catch_env);
                        }
                        self.collect_hoisted_return_info(
                            &h.body.body,
                            catch_env,
                            start_slot_count,
                            true,
                            ret_exprs,
                            ret_slots,
                            has_complex,
                        );
                    }
                    if let Some(fin) = &t.finalizer {
                        let fin_env = self.new_child_env(env);
                        self.collect_hoisted_return_info(
                            &fin.body,
                            fin_env,
                            start_slot_count,
                            in_branch,
                            ret_exprs,
                            ret_slots,
                            has_complex,
                        );
                    }
                }
                Statement::LabeledStatement(l) => self.collect_hoisted_return_info(
                    std::slice::from_ref(&l.body),
                    env,
                    start_slot_count,
                    in_branch,
                    ret_exprs,
                    ret_slots,
                    has_complex,
                ),
                _ => {}
            }
        }
    }

    fn predeclare_hoisted_fn(&mut self, f: &Function<'_>, env: EnvId) {
        let (Some(id), Some(body)) = (&f.id, &f.body) else {
            return;
        };
        let slot = self.declare_binding(env, id.name.as_str());
        let start_slot_count = self.slots.len();
        let hoist_env = self.new_fn_env(env);
        for param in &f.params.items {
            self.predeclare_bindings_in_pattern(&param.pattern, hoist_env);
        }
        if let Some(rest) = &f.params.rest {
            self.predeclare_bindings_in_pattern(&rest.rest.argument, hoist_env);
        }
        let mut ret_exprs = Vec::new();
        let mut ret_slots = Vec::new();
        let mut has_complex = false;
        self.collect_hoisted_return_info(
            &body.statements,
            hoist_env,
            start_slot_count,
            false,
            &mut ret_exprs,
            &mut ret_slots,
            &mut has_complex,
        );
        for &rs in &ret_slots {
            if !self.returned_slots.contains(&rs) {
                self.returned_slots.push(rs);
            }
        }
        let param_has_default: Vec<bool> = f
            .params
            .items
            .iter()
            .map(|p| p.initializer.is_some())
            .collect();
        let param_has_pattern_effect: Vec<bool> = f
            .params
            .items
            .iter()
            .map(|p| pattern_has_deferred_effect(&p.pattern))
            .collect();
        let has_hoisted_body_mutation = !body.statements.is_empty()
            && body
                .statements
                .iter()
                .any(|s| !matches!(s, Statement::ReturnStatement(_)));
        let fn_id = FnId(self.fns.len());
        self.fns.push(FnRetInfo {
            has_return: !ret_exprs.is_empty(),
            ret_exprs,
            ret_slots,
            has_complex_hoisted_return: has_complex,
            has_hoisted_body_mutation,
            param_has_default,
            param_has_pattern_effect,
            param_default_fns: Vec::new(),
            param_pattern_effects: Vec::new(),
            body_effect: StateEffect::default(),
            window_preloads: Vec::new(),
            deferred_windows: Vec::new(),
            callees: Vec::new(),
            is_generator: f.generator,
            generator_segments: Vec::new(),
            generator_has_nested_yield: false,
            body_evaluated: false,
        });
        self.slots[slot.0].assign(Val::Fn(fn_id), false);
    }

    /// Collect all `ObjId`s stored directly or transitively inside `root` (including `root` itself).
    fn collect_obj_descendants(&self, root: ObjId, include_root: bool, out: &mut Vec<ObjId>) {
        let mut stack = vec![root];
        let mut visited = HashSet::new();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur) {
                continue;
            }
            if (include_root || cur != root) && !out.contains(&cur) {
                out.push(cur);
            }
            let obj = &self.objects[cur.0];
            for &kid in &obj.nested_objs {
                stack.push(kid);
            }
            let mut extra = Vec::new();
            collect_val_objs(&obj.web_prefs, &mut extra);
            collect_val_objs(&obj.ever_web_prefs, &mut extra);
            for v in obj.props.values().chain(obj.ever_props.values()) {
                collect_val_objs(v, &mut extra);
            }
            stack.extend(extra);
        }
    }

    /// Conservatively taint every tracked `ObjId` referenced directly by identifiers inside `expr`
    /// (used when a write target like `(cond ? a : b).preload = ui` evaluates to `Val::Unknown`).
    fn taint_referenced_objs_in_expr(&mut self, expr: &Expression<'_>, env: EnvId) {
        match unwrap_paren(expr) {
            Expression::Identifier(id) => {
                if let Some(slot) = self.lookup_slot(env, id.name.as_str()) {
                    let cur = self.slots[slot.0].current.clone();
                    let ever = self.slots[slot.0].ever.clone();
                    self.taint_val(&cur);
                    self.taint_val(&ever);
                }
            }
            Expression::ConditionalExpression(c) => {
                self.taint_referenced_objs_in_expr(&c.consequent, env);
                self.taint_referenced_objs_in_expr(&c.alternate, env);
            }
            Expression::LogicalExpression(l) => {
                self.taint_referenced_objs_in_expr(&l.left, env);
                self.taint_referenced_objs_in_expr(&l.right, env);
            }
            Expression::SequenceExpression(s) => {
                if let Some(last) = s.expressions.last() {
                    self.taint_referenced_objs_in_expr(last, env);
                }
            }
            Expression::StaticMemberExpression(m) => {
                self.taint_referenced_objs_in_expr(&m.object, env);
            }
            Expression::ComputedMemberExpression(m) => {
                self.taint_referenced_objs_in_expr(&m.object, env);
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => {
                    self.taint_referenced_objs_in_expr(&m.object, env);
                }
                ChainElement::ComputedMemberExpression(m) => {
                    self.taint_referenced_objs_in_expr(&m.object, env);
                }
                ChainElement::PrivateFieldExpression(m) => {
                    self.taint_referenced_objs_in_expr(&m.object, env);
                }
                ChainElement::CallExpression(call) => {
                    self.taint_referenced_objs_in_expr(&call.callee, env);
                    for arg in &call.arguments {
                        if let Some(e) = arg.as_expression() {
                            self.taint_referenced_objs_in_expr(e, env);
                        }
                    }
                }
                ChainElement::TSNonNullExpression(t) => {
                    self.taint_referenced_objs_in_expr(&t.expression, env);
                }
            },
            Expression::CallExpression(c) => {
                self.taint_referenced_objs_in_expr(&c.callee, env);
                for arg in &c.arguments {
                    if let Some(e) = arg.as_expression() {
                        self.taint_referenced_objs_in_expr(e, env);
                    }
                }
            }
            _ => {}
        }
    }

    fn obj_chain_tainted(&self, mut cur: ObjId, visited: &mut HashSet<ObjId>) -> bool {
        loop {
            if !visited.insert(cur) {
                return true;
            }
            let obj = &self.objects[cur.0];
            if obj.tainted {
                return true;
            }
            match obj.proto_parent {
                Some(p) => cur = p,
                None => return false,
            }
        }
    }

    /// Own-property-only preload read (used by `{ ...src }` and `Object.assign(target, src)`
    /// because ECMAScript spread / `Object.assign` ONLY copy own enumerable properties!).
    fn resolve_obj_own_preload(&self, id: ObjId, use_ever: bool) -> PathLattice {
        let obj = &self.objects[id.0];
        if obj.tainted {
            return PathLattice::Unknown;
        }
        if use_ever {
            obj.ever_preload.clone()
        } else {
            obj.preload.clone()
        }
    }

    /// Own-property-only `webPreferences` read (for `{ ...src }` and `Object.assign`).
    fn resolve_obj_own_web_prefs(&self, id: ObjId, use_ever: bool) -> Val {
        let obj = &self.objects[id.0];
        if obj.tainted {
            return Val::Unknown;
        }
        if use_ever {
            obj.ever_web_prefs.clone()
        } else {
            obj.web_prefs.clone()
        }
    }

    /// Prototype-chain preload read (used by `obj.preload` and `new BrowserWindow(...)`).
    fn resolve_obj_preload(
        &self,
        id: ObjId,
        use_ever: bool,
        visited: &mut HashSet<ObjId>,
    ) -> PathLattice {
        if !visited.insert(id) {
            return PathLattice::Unknown;
        }
        let obj = &self.objects[id.0];
        if obj.tainted {
            return PathLattice::Unknown;
        }
        let own = if use_ever {
            &obj.ever_preload
        } else {
            &obj.preload
        };
        match own {
            PathLattice::Known(p) => {
                if use_ever {
                    if let Some(proto) = obj.proto_parent {
                        if self.obj_chain_tainted(proto, &mut HashSet::new()) {
                            return PathLattice::Unknown;
                        }
                    }
                }
                PathLattice::Known(p.clone())
            }
            PathLattice::Unknown => PathLattice::Unknown,
            PathLattice::Absent => {
                if let Some(proto) = obj.proto_parent {
                    self.resolve_obj_preload(proto, use_ever, visited)
                } else {
                    PathLattice::Absent
                }
            }
        }
    }

    /// Prototype-chain `webPreferences` read.
    fn resolve_obj_web_prefs(
        &self,
        id: ObjId,
        use_ever: bool,
        visited: &mut HashSet<ObjId>,
    ) -> Val {
        if !visited.insert(id) {
            return Val::Unknown;
        }
        let obj = &self.objects[id.0];
        if obj.tainted {
            return Val::Unknown;
        }
        let own = if use_ever {
            &obj.ever_web_prefs
        } else {
            &obj.web_prefs
        };
        match own {
            Val::Absent => {
                if let Some(proto) = obj.proto_parent {
                    self.resolve_obj_web_prefs(proto, use_ever, visited)
                } else {
                    Val::Absent
                }
            }
            other => other.clone(),
        }
    }

    /// Prototype-chain arbitrary property read (e.g. `registry.prefs`, `list[0]`).
    fn resolve_obj_prop(
        &self,
        id: ObjId,
        prop: &str,
        use_ever: bool,
        visited: &mut HashSet<ObjId>,
    ) -> Val {
        if !visited.insert(id) {
            return Val::Unknown;
        }
        let obj = &self.objects[id.0];
        if obj.tainted {
            return Val::Unknown;
        }
        if let Some(&live_slot) = obj.live_slots.get(prop) {
            return if use_ever {
                self.slots[live_slot.0].ever.clone()
            } else {
                self.slots[live_slot.0].current.clone()
            };
        }
        let map = if use_ever {
            &obj.ever_props
        } else {
            &obj.props
        };
        if let Some(v) = map.get(prop) {
            return v.clone();
        }
        if let Some(proto) = obj.proto_parent {
            self.resolve_obj_prop(proto, prop, use_ever, visited)
        } else {
            Val::Absent
        }
    }

    /// Evaluate a property read `base[prop]` (or `base?.[prop]`), preserving exact `Val::Obj`
    /// aliases AND collecting `Val::MaybeObjs` conservatively whenever a base is tainted, a dynamic
    /// key is used, or multiple candidate objects are present — NEVER collapsing tracked objects
    /// into an amnesiac `Val::Unknown`!
    fn eval_member_read(&self, base: Val, prop: Option<&str>) -> Val {
        match base {
            Val::Obj(id) => {
                if self.objects[id.0].tainted {
                    let mut objs = Vec::new();
                    self.collect_obj_descendants(id, false, &mut objs);
                    return if objs.is_empty() {
                        Val::Unknown
                    } else {
                        Val::MaybeObjs(objs)
                    };
                }
                if let Some(p) = prop {
                    if let Some(&live_slot) = self.objects[id.0].live_slots.get(p) {
                        return self.slots[live_slot.0].current.clone();
                    }
                }
                match prop {
                    Some("webPreferences") => {
                        self.resolve_obj_web_prefs(id, false, &mut HashSet::new())
                    }
                    Some("preload") => {
                        match self.resolve_obj_preload(id, false, &mut HashSet::new()) {
                            PathLattice::Known(p) => Val::KnownPath(p),
                            PathLattice::Absent => Val::Absent,
                            PathLattice::Unknown => Val::Unknown,
                        }
                    }
                    Some(other) => self.resolve_obj_prop(id, other, false, &mut HashSet::new()),
                    None => {
                        let mut objs = Vec::new();
                        self.collect_obj_descendants(id, false, &mut objs);
                        if objs.is_empty() {
                            Val::Unknown
                        } else {
                            Val::MaybeObjs(objs)
                        }
                    }
                }
            }
            Val::MaybeObjs(ids) => {
                let mut objs = Vec::new();
                for id in ids {
                    let sub = self.eval_member_read(Val::Obj(id), prop);
                    collect_val_objs(&sub, &mut objs);
                    if matches!(sub, Val::Unknown) {
                        self.collect_obj_descendants(id, false, &mut objs);
                    }
                }
                if objs.is_empty() {
                    Val::Unknown
                } else {
                    Val::MaybeObjs(objs)
                }
            }
            Val::PathModule => match prop {
                Some("win32") => {
                    if self.path_module_mutated {
                        Val::Unknown
                    } else {
                        Val::PathModule
                    }
                }
                Some("posix") => {
                    if self.path_module_mutated {
                        Val::Unknown
                    } else {
                        Val::PathPosixModule
                    }
                }
                _ => Val::Unknown,
            },
            Val::PathPosixModule => match prop {
                Some("win32") => {
                    if self.path_module_mutated {
                        Val::Unknown
                    } else {
                        Val::PathModule
                    }
                }
                Some("posix") => {
                    if self.path_module_mutated {
                        Val::Unknown
                    } else {
                        Val::PathPosixModule
                    }
                }
                _ => Val::Unknown,
            },
            Val::ReflectModule => match prop {
                Some("construct") => Val::ReflectConstruct,
                Some("apply") => Val::ReflectApply,
                _ => Val::Unknown,
            },
            Val::FunctionModule => match prop {
                Some("prototype") => Val::FunctionProto,
                _ => Val::Unknown,
            },
            Val::FunctionProto => match prop {
                Some("bind") => Val::FnProtoBind,
                Some("call") => Val::FnProtoCall,
                Some("apply") => Val::FnProtoApply,
                _ => Val::Unknown,
            },
            Val::ProcessModule => match prop {
                Some("getBuiltinModule") => Val::ProcessGetBuiltinModule,
                _ => Val::Unknown,
            },
            Val::NodeModuleModule => match prop {
                Some("createRequire") => Val::CreateRequireFn,
                Some("_cache") => Val::RequireCache,
                _ => Val::Unknown,
            },
            Val::RequireFn(ref dir) | Val::ModuleRequireMethod(ref dir) => match prop {
                Some("resolve") => Val::RequireResolveFn(dir.clone()),
                Some("cache") => Val::RequireCache,
                Some("main") => Val::RequireMainObj,
                _ => Val::Unknown,
            },
            Val::RequireMainObj => match prop {
                Some("require") => Val::RequireFn(self.entry_main_dir.clone()),
                _ => Val::Unknown,
            },
            Val::RequireCache => {
                if let Some(key) = prop {
                    if let Some(rel) = key.strip_prefix("__archive_abs__/") {
                        let cjs_key = canonical_module_cache_key_for_format(rel, None, false);
                        if let Some(info) = self.loaded_modules.get(&cjs_key) {
                            if let Some(m_obj) = info.cjs_module_obj {
                                return Val::Obj(m_obj);
                            }
                        }
                    }
                }
                Val::Unknown
            }
            Val::ImportMetaObj => match prop {
                Some("url") => Val::FileUrl {
                    path: self.current_file_rel.clone(),
                    is_dir: false,
                },
                _ => Val::Unknown,
            },
            Val::FileUrl { ref path, is_dir } => match prop {
                Some("href") => Val::FileUrl {
                    path: path.clone(),
                    is_dir,
                },
                _ => Val::Unknown,
            },
            Val::EventEmitterCtor => match prop {
                Some("EventEmitter") => Val::EventEmitterCtor,
                _ => Val::Unknown,
            },
            Val::LocalClass(cid) => {
                if let Some(name) = prop {
                    if let Some(&fid) = self.local_classes[cid].static_methods.get(name) {
                        Val::Fn(fid)
                    } else if let Some(v) = self.local_classes[cid].static_props.get(name) {
                        v.clone()
                    } else {
                        Val::Unknown
                    }
                } else {
                    Val::Unknown
                }
            }
            Val::BrowserWindowSubclass(sub_idx) => {
                if let Some(name) = prop {
                    if let Some(&fid) = self.bw_subclasses[sub_idx].static_methods.get(name) {
                        Val::Fn(fid)
                    } else if let Some(v) = self.bw_subclasses[sub_idx].static_props.get(name) {
                        v.clone()
                    } else {
                        Val::Unknown
                    }
                } else {
                    Val::Unknown
                }
            }
            Val::ElectronModule => match prop {
                Some("BrowserWindow") => Val::BrowserWindowCtor,
                Some("app") => Val::Native(NativeApi::ElectronApp),
                _ => Val::Unknown,
            },
            Val::Native(NativeApi::Array) if prop == Some("from") => {
                Val::Native(NativeApi::ArrayFrom)
            }
            _ => Val::Unknown,
        }
    }

    /// Member read that also invokes class `static get <prop>()` accessors ONLY when accessed.
    fn eval_member_read_mut(&mut self, base: Val, prop: Option<&str>) -> Val {
        match base {
            Val::Obj(id) => {
                let value = self.eval_member_read(Val::Obj(id), prop);
                if let Val::Getter(fid) = value {
                    self.invoke_fn_effects(fid, Some(&[]), false);
                    self.resolve_fn_return(fid, &mut HashSet::new())
                } else {
                    value
                }
            }
            Val::LocalClass(cid) => {
                if let Some(name) = prop {
                    if let Some(&fid) = self.local_classes[cid].static_getters.get(name) {
                        self.invoke_fn_effects(fid, None, false);
                        return self.resolve_fn_return(fid, &mut HashSet::new());
                    }
                } else {
                    let getters: Vec<FnId> = self.local_classes[cid]
                        .static_getters
                        .values()
                        .copied()
                        .collect();
                    for fid in getters {
                        self.invoke_fn_effects(fid, None, false);
                    }
                }
                self.eval_member_read(Val::LocalClass(cid), prop)
            }
            Val::BrowserWindowSubclass(sub_idx) => {
                if let Some(name) = prop {
                    if let Some(&fid) = self.bw_subclasses[sub_idx].static_getters.get(name) {
                        self.invoke_fn_effects(fid, None, false);
                        return self.resolve_fn_return(fid, &mut HashSet::new());
                    }
                } else {
                    let getters: Vec<FnId> = self.bw_subclasses[sub_idx]
                        .static_getters
                        .values()
                        .copied()
                        .collect();
                    for fid in getters {
                        self.invoke_fn_effects(fid, None, false);
                    }
                }
                self.eval_member_read(Val::BrowserWindowSubclass(sub_idx), prop)
            }
            other => self.eval_member_read(other, prop),
        }
    }

    fn extract_window_preload_from_val(&self, val: &Val, use_ever: bool) -> PathLattice {
        match val {
            Val::Absent | Val::Nullish | Val::Null => PathLattice::Absent,
            Val::Unknown
            | Val::Native(_)
            | Val::Getter(_)
            | Val::PrimitiveNonUndefined
            | Val::MaybeObjs(_)
            | Val::Fn(_)
            | Val::LocalParam
            | Val::KnownPath(_)
            | Val::RawString(_)
            | Val::BrowserWindowCtor
            | Val::BrowserWindowSubclass(_)
            | Val::BoundBrowserWindowCtor(_)
            | Val::ElectronModule
            | Val::LocalClass(_)
            | Val::PathModule
            | Val::PathPosixModule
            | Val::ReflectModule
            | Val::ReflectConstruct
            | Val::ReflectApply
            | Val::FunctionModule
            | Val::FunctionProto
            | Val::FnProtoBind
            | Val::FnProtoCall
            | Val::FnProtoApply
            | Val::BoundFnProtoCall(_)
            | Val::ProcessModule
            | Val::ProcessGetBuiltinModule
            | Val::NodeModuleModule
            | Val::CreateRequireFn
            | Val::RequireFn(_)
            | Val::ModuleRequireMethod(_)
            | Val::BoundRequireFn(_, _)
            | Val::RequireResolveFn(_)
            | Val::RequireCache
            | Val::RequireMainObj
            | Val::ImportMetaObj
            | Val::FileUrl { .. }
            | Val::GeneratorObj(_)
            | Val::EventEmitterCtor
            | Val::EventEmitterObj(_) => PathLattice::Unknown,
            Val::Obj(opts_id) => {
                let wp_val = self.resolve_obj_web_prefs(*opts_id, use_ever, &mut HashSet::new());
                match wp_val {
                    Val::Absent => PathLattice::Absent,
                    Val::Obj(wp_id) => {
                        self.resolve_obj_preload(wp_id, use_ever, &mut HashSet::new())
                    }
                    _ => PathLattice::Unknown,
                }
            }
        }
    }

    fn eval_deferred_val_mode(&self, dv: &DeferredVal, use_ever: bool) -> Val {
        match dv {
            DeferredVal::Absent => Val::Absent,
            DeferredVal::Unknown => Val::Unknown,
            DeferredVal::KnownPath(p) => Val::KnownPath(p.clone()),
            DeferredVal::Obj(id) => Val::Obj(*id),
            DeferredVal::Slot(slot) => {
                if use_ever {
                    self.slots[slot.0].ever.clone()
                } else {
                    self.slots[slot.0].current.clone()
                }
            }
            DeferredVal::PropAccess { base, prop } => {
                let b = self.eval_deferred_val_mode(base, use_ever);
                match b {
                    Val::Obj(id) => {
                        if prop == "webPreferences" {
                            self.resolve_obj_web_prefs(id, use_ever, &mut HashSet::new())
                        } else if prop == "preload" {
                            match self.resolve_obj_preload(id, use_ever, &mut HashSet::new()) {
                                PathLattice::Known(p) => Val::KnownPath(p),
                                PathLattice::Absent => Val::Absent,
                                PathLattice::Unknown => Val::Unknown,
                            }
                        } else {
                            self.resolve_obj_prop(id, prop, use_ever, &mut HashSet::new())
                        }
                    }
                    _ => Val::Unknown,
                }
            }
            DeferredVal::GlobalPath => {
                if self.path_module_mutated {
                    Val::Unknown
                } else {
                    Val::PathModule
                }
            }
            DeferredVal::PathCall {
                recv,
                resolved_path,
                has_backslash,
            } => {
                if self.path_module_mutated || self.dirname_mutated {
                    Val::Unknown
                } else {
                    match self.eval_deferred_val_mode(recv, use_ever) {
                        Val::PathModule => Val::KnownPath(resolved_path.clone()),
                        Val::PathPosixModule if !*has_backslash => {
                            Val::KnownPath(resolved_path.clone())
                        }
                        _ => Val::Unknown,
                    }
                }
            }
            DeferredVal::InlineObj {
                preload: _,
                web_prefs,
                spreads,
                tainted,
            } => {
                if *tainted {
                    return Val::Unknown;
                }
                let mut acc_wp = Val::Absent;
                for sp in spreads {
                    let sv = self.eval_deferred_val_mode(sp, use_ever);
                    match sv {
                        Val::Obj(id) => {
                            if self.objects[id.0].tainted {
                                acc_wp = Val::Unknown;
                            } else {
                                let sp_wp = self.resolve_obj_own_web_prefs(id, use_ever);
                                if !matches!(sp_wp, Val::Absent) {
                                    acc_wp = sp_wp;
                                }
                            }
                        }
                        Val::Absent => {}
                        _ => acc_wp = Val::Unknown,
                    }
                }
                let own_wp = self.eval_deferred_val_mode(web_prefs, use_ever);
                if !matches!(own_wp, Val::Absent) {
                    acc_wp = own_wp;
                }
                match acc_wp {
                    Val::Absent => Val::Absent,
                    Val::Obj(id) => Val::Obj(id),
                    _ => Val::Unknown,
                }
            }
        }
    }

    fn extract_deferred_window_preload(&self, dv: &DeferredVal) -> PathLattice {
        self.extract_deferred_window_preload_mode(dv, true)
    }

    fn extract_deferred_window_preload_mode(
        &self,
        dv: &DeferredVal,
        use_ever: bool,
    ) -> PathLattice {
        match dv {
            DeferredVal::InlineObj {
                preload: _,
                web_prefs,
                spreads,
                tainted,
            } => {
                if *tainted {
                    return PathLattice::Unknown;
                }
                let mut wp_preload: Option<PathLattice> = None;
                for sp in spreads {
                    let sv = self.eval_deferred_val_mode(sp, use_ever);
                    match sv {
                        Val::Obj(id) => {
                            if self.objects[id.0].tainted {
                                wp_preload = Some(PathLattice::Unknown);
                            } else {
                                let wp_val = self.resolve_obj_own_web_prefs(id, use_ever);
                                match wp_val {
                                    Val::Absent => {}
                                    Val::Obj(wp_id) => {
                                        wp_preload = Some(self.resolve_obj_preload(
                                            wp_id,
                                            use_ever,
                                            &mut HashSet::new(),
                                        ));
                                    }
                                    _ => wp_preload = Some(PathLattice::Unknown),
                                }
                            }
                        }
                        Val::Absent => {}
                        _ => wp_preload = Some(PathLattice::Unknown),
                    }
                }
                match web_prefs.as_ref() {
                    DeferredVal::Absent => wp_preload.unwrap_or(PathLattice::Absent),
                    DeferredVal::InlineObj {
                        preload,
                        spreads: wp_spreads,
                        tainted: wp_tainted,
                        ..
                    } => {
                        if *wp_tainted {
                            return PathLattice::Unknown;
                        }
                        let mut p = PathLattice::Absent;
                        for sp in wp_spreads {
                            let sv = self.eval_deferred_val_mode(sp, use_ever);
                            match sv {
                                Val::Obj(id) => {
                                    let sp_p = self.resolve_obj_own_preload(id, use_ever);
                                    if !matches!(sp_p, PathLattice::Absent) {
                                        p = sp_p;
                                    }
                                }
                                Val::Absent => {}
                                _ => p = PathLattice::Unknown,
                            }
                        }
                        match preload.as_ref() {
                            DeferredVal::Absent => p,
                            other => match self.eval_deferred_val_mode(other, use_ever) {
                                Val::KnownPath(path) => PathLattice::Known(path),
                                Val::RawString(raw) if !is_absolute_path_segment(&raw) => {
                                    normalize_archive_rel_path(&self.main_dir, &raw)
                                        .map(PathLattice::Known)
                                        .unwrap_or(PathLattice::Unknown)
                                }
                                _ => PathLattice::Unknown,
                            },
                        }
                    }
                    other => match self.eval_deferred_val_mode(other, use_ever) {
                        Val::Absent => wp_preload.unwrap_or(PathLattice::Absent),
                        Val::Obj(wp_id) => {
                            self.resolve_obj_preload(wp_id, use_ever, &mut HashSet::new())
                        }
                        _ => PathLattice::Unknown,
                    },
                }
            }
            other => {
                let v = self.eval_deferred_val_mode(other, use_ever);
                self.extract_window_preload_from_val(&v, use_ever)
            }
        }
    }

    fn snapshot_deferred_expr(&mut self, expr: &Expression<'_>, env: EnvId) -> DeferredVal {
        let e = unwrap_paren(expr);
        match e {
            Expression::Identifier(id) => {
                if let Some(slot) = self.lookup_slot(env, id.name.as_str()) {
                    DeferredVal::Slot(slot)
                } else if id.name.as_str() == "path" {
                    DeferredVal::GlobalPath
                } else {
                    DeferredVal::Unknown
                }
            }
            Expression::ObjectExpression(obj_expr) => {
                // Evaluate in source order so spreads AFTER explicit properties override properly!
                let mut has_post_spread_override = false;
                let mut saw_explicit_preload = false;
                let mut saw_explicit_wp = false;
                let mut preload = DeferredVal::Absent;
                let mut web_prefs = DeferredVal::Absent;
                let mut spreads = Vec::new();
                let mut tainted = false;
                for prop_kind in &obj_expr.properties {
                    match prop_kind {
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            let snap = self.snapshot_deferred_expr(&sp.argument, env);
                            let _ = self.eval_expr(&sp.argument, env);
                            if saw_explicit_preload || saw_explicit_wp {
                                has_post_spread_override = true;
                            }
                            spreads.push(snap);
                        }
                        ObjectPropertyKind::ObjectProperty(prop) => {
                            let key_name = self.eval_property_key(&prop.key, env);
                            if prop.kind != PropertyKind::Init {
                                if matches!(
                                    key_name.as_deref(),
                                    Some("preload" | "webPreferences") | None
                                ) {
                                    tainted = true;
                                }
                                let _ = self.eval_expr(&prop.value, env);
                                continue;
                            }
                            match key_name.as_deref() {
                                Some("__proto__") => {
                                    tainted = true;
                                    let _ = self.eval_expr(&prop.value, env);
                                }
                                Some("preload") => {
                                    saw_explicit_preload = true;
                                    preload = self.snapshot_deferred_expr(&prop.value, env);
                                    let _ = self.eval_expr(&prop.value, env);
                                }
                                Some("webPreferences") => {
                                    saw_explicit_wp = true;
                                    web_prefs = self.snapshot_deferred_expr(&prop.value, env);
                                    let _ = self.eval_expr(&prop.value, env);
                                }
                                Some(_) => {
                                    let _ = self.eval_expr(&prop.value, env);
                                }
                                None => {
                                    tainted = true;
                                    let _ = self.eval_expr(&prop.value, env);
                                }
                            }
                        }
                    }
                }
                if has_post_spread_override {
                    // Defer to exact order evaluation by eagerly building the object literal
                    // if no captured slots are involved, or failing closed when ambiguous.
                    if let Val::Obj(id) = self.eval_object_literal(obj_expr, env) {
                        return DeferredVal::Obj(id);
                    }
                    return DeferredVal::Unknown;
                }
                DeferredVal::InlineObj {
                    preload: Box::new(preload),
                    web_prefs: Box::new(web_prefs),
                    spreads,
                    tainted,
                }
            }
            Expression::StaticMemberExpression(m) => {
                let base = self.snapshot_deferred_expr(&m.object, env);
                DeferredVal::PropAccess {
                    base: Box::new(base),
                    prop: m.property.name.as_str().to_owned(),
                }
            }
            Expression::ComputedMemberExpression(m) => {
                let base = self.snapshot_deferred_expr(&m.object, env);
                if let Some(prop) = self.eval_string_expr(&m.expression, env) {
                    DeferredVal::PropAccess {
                        base: Box::new(base),
                        prop,
                    }
                } else {
                    DeferredVal::Unknown
                }
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => {
                    let base = self.snapshot_deferred_expr(&m.object, env);
                    DeferredVal::PropAccess {
                        base: Box::new(base),
                        prop: m.property.name.as_str().to_owned(),
                    }
                }
                ChainElement::ComputedMemberExpression(m) => {
                    let base = self.snapshot_deferred_expr(&m.object, env);
                    if let Some(prop) = self.eval_string_expr(&m.expression, env) {
                        DeferredVal::PropAccess {
                            base: Box::new(base),
                            prop,
                        }
                    } else {
                        DeferredVal::Unknown
                    }
                }
                ChainElement::TSNonNullExpression(t) => {
                    self.snapshot_deferred_expr(&t.expression, env)
                }
                _ => match self.eval_expr(e, env) {
                    Val::KnownPath(p) => DeferredVal::KnownPath(p),
                    Val::Obj(id) => DeferredVal::Obj(id),
                    Val::Absent => DeferredVal::Absent,
                    _ => DeferredVal::Unknown,
                },
            },
            Expression::CallExpression(call) => {
                if let Some((recv, Some(method))) = member_prop_name(&call.callee) {
                    if matches!(method.as_str(), "join" | "resolve") && !call.arguments.is_empty() {
                        let is_posix = self.is_path_receiver(recv, env).unwrap_or(false);
                        let has_backslash = call.arguments.iter().skip(1).any(|a| {
                            a.as_expression()
                                .and_then(static_string_expr)
                                .is_some_and(|s| s.contains('\\'))
                        });
                        if let Val::KnownPath(resolved_path) = self.eval_path_join_or_resolve(
                            method.as_str(),
                            &call.arguments,
                            is_posix,
                            env,
                        ) {
                            let recv_snap = self.snapshot_deferred_expr(recv, env);
                            return DeferredVal::PathCall {
                                recv: Box::new(recv_snap),
                                resolved_path,
                                has_backslash,
                            };
                        }
                    }
                }
                match self.eval_expr(e, env) {
                    Val::KnownPath(p) => DeferredVal::KnownPath(p),
                    Val::Obj(id) => DeferredVal::Obj(id),
                    Val::Absent => DeferredVal::Absent,
                    _ => DeferredVal::Unknown,
                }
            }
            _ => match self.eval_expr(e, env) {
                Val::KnownPath(p) => DeferredVal::KnownPath(p),
                Val::Obj(id) => DeferredVal::Obj(id),
                Val::Absent => DeferredVal::Absent,
                _ => DeferredVal::Unknown,
            },
        }
    }

    fn predeclare_bindings_in_pattern(&mut self, pat: &BindingPattern<'_>, env: EnvId) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                self.declare_binding(env, id.name.as_str());
            }
            BindingPattern::ObjectPattern(obj) => {
                for prop in &obj.properties {
                    self.predeclare_bindings_in_pattern(&prop.value, env);
                }
                if let Some(rest) = &obj.rest {
                    self.predeclare_bindings_in_pattern(&rest.argument, env);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for el in arr.elements.iter().flatten() {
                    self.predeclare_bindings_in_pattern(el, env);
                }
                if let Some(rest) = &arr.rest {
                    self.predeclare_bindings_in_pattern(&rest.argument, env);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                self.predeclare_bindings_in_pattern(&ap.left, env);
            }
        }
    }

    fn static_switch_const(expr: &Expression<'_>) -> Option<SwitchConst> {
        match unwrap_paren(expr) {
            Expression::NumericLiteral(n) if !n.value.is_nan() => Some(SwitchConst::Num(n.value)),
            Expression::UnaryExpression(u) => {
                if let Expression::NumericLiteral(n) = unwrap_paren(&u.argument) {
                    if n.value.is_nan() {
                        return None;
                    }
                    match u.operator {
                        UnaryOperator::UnaryNegation => Some(SwitchConst::Num(-n.value)),
                        UnaryOperator::UnaryPlus => Some(SwitchConst::Num(n.value)),
                        _ => None,
                    }
                } else {
                    None
                }
            }
            Expression::StringLiteral(s) => {
                s.value.as_str().map(|v| SwitchConst::Str(v.to_owned()))
            }
            Expression::TemplateLiteral(t) if t.expressions.is_empty() && t.quasis.len() == 1 => t
                .quasis[0]
                .value
                .cooked
                .as_ref()
                .and_then(|c| c.as_str())
                .map(|v| SwitchConst::Str(v.to_owned())),
            Expression::BooleanLiteral(b) => Some(SwitchConst::Bool(b.value)),
            Expression::NullLiteral(_) => Some(SwitchConst::Null),
            _ => None,
        }
    }

    fn propagate_loop_body_flow(bf: StmtFlow) -> StmtFlow {
        if !bf.always_abrupt {
            return StmtFlow::default();
        }
        if bf.always_exits_fn || bf.always_throws {
            return bf;
        }
        if matches!(bf.break_target, Some(Some(_))) || matches!(bf.continue_target, Some(Some(_))) {
            return bf;
        }
        // Unlabeled `break;` or `continue;` terminates/continues only this loop.
        StmtFlow::default()
    }

    fn collect_pattern_export_names(pat: &BindingPattern<'_>, out: &mut HashSet<String>) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                out.insert(id.name.as_str().to_owned());
            }
            BindingPattern::ObjectPattern(obj) => {
                for prop in &obj.properties {
                    Self::collect_pattern_export_names(&prop.value, out);
                }
                if let Some(rest) = &obj.rest {
                    Self::collect_pattern_export_names(&rest.argument, out);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for el in arr.elements.iter().flatten() {
                    Self::collect_pattern_export_names(el, out);
                }
                if let Some(rest) = &arr.rest {
                    Self::collect_pattern_export_names(&rest.argument, out);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                Self::collect_pattern_export_names(&ap.left, out);
            }
        }
    }

    fn record_esm_explicit_export(
        &mut self,
        esm_obj: ObjId,
        exp_name: &str,
        origin: (String, String),
        live_slot: Option<SlotId>,
        val: Val,
    ) {
        let obj = &mut self.objects[esm_obj.0];
        obj.explicit_exports.insert(exp_name.to_owned());
        obj.export_origins.insert(exp_name.to_owned(), Some(origin));
        if let Some(slot) = live_slot {
            obj.live_slots.insert(exp_name.to_owned(), slot);
        } else {
            obj.live_slots.remove(exp_name);
        }
        obj.record_nested(&val);
        obj.props.insert(exp_name.to_owned(), val.clone());
        obj.ever_props.insert(exp_name.to_owned(), val);
    }

    fn apply_esm_star_export(&mut self, esm_obj: ObjId, info: &LoadedModuleInfo) {
        // Collect all non-"default" export names from the source module together with their
        // canonical origin `(origin_module_rel, origin_name)` (or `None` if already conflicted).
        let mut candidates: Vec<(
            String,
            Option<(String, String)>,
            Option<SlotId>,
            Option<Val>,
        )> = Vec::new();
        if info.is_esm {
            let src_obj = &self.objects[info.esm_exports_obj.0];
            let mut all_keys: HashSet<String> = src_obj.props.keys().cloned().collect();
            all_keys.extend(src_obj.live_slots.keys().cloned());
            all_keys.extend(src_obj.export_origins.keys().cloned());
            for k in all_keys {
                if k == "default" {
                    continue;
                }
                let origin = match src_obj.export_origins.get(&k) {
                    Some(opt) => opt.clone(),
                    None => Some((info.module_rel.clone(), k.clone())),
                };
                let slot = src_obj.live_slots.get(&k).copied();
                let val = src_obj.props.get(&k).cloned();
                candidates.push((k, origin, slot, val));
            }
        } else if let Val::Obj(cjs_oid) = info.cjs_exports {
            let src_props = self.objects[cjs_oid.0].props.clone();
            for (k, v) in src_props {
                if k == "default" {
                    continue;
                }
                let origin = Some((info.module_rel.clone(), k.clone()));
                candidates.push((k, origin, None, Some(v)));
            }
        }

        for (k, src_origin, src_slot, src_val) in candidates {
            if self.objects[esm_obj.0].explicit_exports.contains(&k) {
                continue;
            }
            match self.objects[esm_obj.0].export_origins.get(&k).cloned() {
                None => {
                    self.objects[esm_obj.0]
                        .export_origins
                        .insert(k.clone(), src_origin.clone());
                    if src_origin.is_some() {
                        if let Some(s) = src_slot {
                            self.objects[esm_obj.0].live_slots.insert(k.clone(), s);
                        }
                        if let Some(v) = src_val {
                            self.objects[esm_obj.0].record_nested(&v);
                            self.objects[esm_obj.0].props.insert(k.clone(), v.clone());
                            self.objects[esm_obj.0].ever_props.insert(k, v);
                        }
                    }
                }
                Some(Some(existing_origin)) => {
                    if src_origin.as_ref() == Some(&existing_origin) {
                        // Diamond star re-export pointing to the exact same origin binding:
                        // NOT a conflict per ES spec `ResolveExport`.
                    } else {
                        // Distinct star origins conflict: ES spec omits this binding from the
                        // module namespace (and therefore CJS `require(esm)` sees NO
                        // `'module.exports'` override regardless of `export *` order!).
                        let dst = &mut self.objects[esm_obj.0];
                        dst.export_origins.insert(k.clone(), None);
                        dst.live_slots.remove(&k);
                        dst.props.remove(&k);
                        dst.ever_props.remove(&k);
                    }
                }
                Some(None) => {
                    // Already conflicted; keep omitted.
                }
            }
        }
    }

    fn predeclare_stmts(&mut self, stmts: &[Statement<'_>], env: EnvId) {
        if self.envs[env.0].is_var_scope {
            self.hoist_var_decls_in_stmts(stmts, env);
        }
        // Pre-record all explicit export names declared by this module so `export *` never
        // overwrites or conflicts with an explicit export regardless of statement order.
        if let Some(esm_obj) = self.current_esm_exports {
            let mut explicit_names = HashSet::new();
            for stmt in stmts {
                match stmt {
                    Statement::ExportDeclaration(exp) => match &exp.declaration {
                        Declaration::VariableDeclaration(vd) => {
                            for decl in &vd.declarations {
                                Self::collect_pattern_export_names(&decl.id, &mut explicit_names);
                            }
                        }
                        Declaration::FunctionDeclaration(f) => {
                            if let Some(id) = &f.id {
                                explicit_names.insert(id.name.as_str().to_owned());
                            }
                        }
                        Declaration::ClassDeclaration(c) => {
                            if let Some(id) = &c.id {
                                explicit_names.insert(id.name.as_str().to_owned());
                            }
                        }
                        _ => {}
                    },
                    Statement::ExportNamedDeclaration(exp) => {
                        for sp in &exp.specifiers {
                            explicit_names.insert(sp.exported.name().as_str().to_owned());
                        }
                    }
                    Statement::ExportFromDeclaration(exp) => {
                        for sp in &exp.specifiers {
                            explicit_names.insert(sp.exported.name().as_str().to_owned());
                        }
                    }
                    Statement::ExportDefaultDeclaration(_) => {
                        explicit_names.insert("default".to_owned());
                    }
                    Statement::ExportAllDeclaration(exp) => {
                        if let Some(alias) = &exp.exported {
                            explicit_names.insert(alias.name().as_str().to_owned());
                        }
                    }
                    _ => {}
                }
            }
            self.objects[esm_obj.0]
                .explicit_exports
                .extend(explicit_names);
        }
        for stmt in stmts {
            match stmt {
                Statement::VariableDeclaration(vd) => {
                    let target_env = if vd.kind == VariableDeclarationKind::Var {
                        self.var_env_of(env)
                    } else {
                        env
                    };
                    for decl in &vd.declarations {
                        self.predeclare_bindings_in_pattern(&decl.id, target_env);
                    }
                }
                Statement::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        self.declare_binding(env, id.name.as_str());
                    }
                }
                Statement::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        self.declare_binding(env, id.name.as_str());
                    }
                }
                Statement::ExportDeclaration(exp) => match &exp.declaration {
                    Declaration::VariableDeclaration(vd) => {
                        let target_env = if vd.kind == VariableDeclarationKind::Var {
                            self.var_env_of(env)
                        } else {
                            env
                        };
                        for decl in &vd.declarations {
                            self.predeclare_bindings_in_pattern(&decl.id, target_env);
                        }
                    }
                    Declaration::FunctionDeclaration(f) => {
                        if let Some(id) = &f.id {
                            self.declare_binding(env, id.name.as_str());
                        }
                    }
                    Declaration::ClassDeclaration(c) => {
                        if let Some(id) = &c.id {
                            self.declare_binding(env, id.name.as_str());
                        }
                    }
                    _ => {}
                },
                Statement::ImportDeclaration(imp) => {
                    let source_str = imp.source.value.as_str().unwrap_or("");
                    let loaded_info = if !matches!(
                        source_str,
                        "electron"
                            | "path"
                            | "node:path"
                            | "path/win32"
                            | "node:path/win32"
                            | "path/posix"
                            | "node:path/posix"
                            | "module"
                            | "node:module"
                            | "events"
                            | "node:events"
                    ) && !is_node_builtin_specifier(source_str)
                    {
                        let cur_dir = self.main_dir.clone();
                        self.load_archive_module_from(&cur_dir, source_str, true)
                    } else {
                        None
                    };
                    if let Some(specs) = &imp.specifiers {
                        for spec in specs {
                            match spec {
                                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                    let imported = s.imported.name().as_str();
                                    if let Some(ref info) = loaded_info {
                                        if info.is_esm {
                                            if let Some(&live_slot) =
                                                info.esm_export_slots.get(imported)
                                            {
                                                self.envs[env.0].bindings.insert(
                                                    s.local.name.as_str().to_owned(),
                                                    live_slot,
                                                );
                                                continue;
                                            }
                                            let slot =
                                                self.declare_binding(env, s.local.name.as_str());
                                            let v = self.eval_member_read(
                                                Val::Obj(info.esm_exports_obj),
                                                Some(imported),
                                            );
                                            self.slots[slot.0].assign(v, false);
                                        } else {
                                            let slot =
                                                self.declare_binding(env, s.local.name.as_str());
                                            let cjs_val = self.live_cjs_exports(info);
                                            let v = if imported == "default" {
                                                cjs_val
                                            } else {
                                                self.eval_member_read(cjs_val, Some(imported))
                                            };
                                            self.slots[slot.0].assign(v, false);
                                        }
                                    } else {
                                        let slot = self.declare_binding(env, s.local.name.as_str());
                                        if source_str == "electron" {
                                            let value = self.eval_member_read(
                                                Val::ElectronModule,
                                                Some(imported),
                                            );
                                            self.slots[slot.0].assign(value, false);
                                        } else if matches!(source_str, "path" | "node:path")
                                            && imported == "win32"
                                        {
                                            self.slots[slot.0].assign(Val::PathModule, false);
                                        } else if matches!(source_str, "path" | "node:path")
                                            && imported == "posix"
                                        {
                                            self.slots[slot.0].assign(Val::PathPosixModule, false);
                                        } else if matches!(source_str, "module" | "node:module")
                                            && imported == "createRequire"
                                        {
                                            self.slots[slot.0].assign(Val::CreateRequireFn, false);
                                        } else if matches!(source_str, "module" | "node:module")
                                            && imported == "_cache"
                                        {
                                            self.slots[slot.0].assign(Val::RequireCache, false);
                                        } else if matches!(source_str, "events" | "node:events")
                                            && imported == "EventEmitter"
                                        {
                                            self.slots[slot.0].assign(Val::EventEmitterCtor, false);
                                        }
                                    }
                                }
                                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                    if let Some(ref info) = loaded_info {
                                        if info.is_esm {
                                            if let Some(&live_slot) =
                                                info.esm_export_slots.get("default")
                                            {
                                                self.envs[env.0].bindings.insert(
                                                    s.local.name.as_str().to_owned(),
                                                    live_slot,
                                                );
                                                continue;
                                            }
                                            let slot =
                                                self.declare_binding(env, s.local.name.as_str());
                                            let def = self.eval_member_read(
                                                Val::Obj(info.esm_exports_obj),
                                                Some("default"),
                                            );
                                            self.slots[slot.0].assign(def, false);
                                        } else {
                                            // CJS target: default import is ALWAYS `module.exports`,
                                            // never `module.exports.default`!
                                            let slot =
                                                self.declare_binding(env, s.local.name.as_str());
                                            let cjs_val = self.live_cjs_exports(info);
                                            self.slots[slot.0].assign(cjs_val, false);
                                        }
                                    } else {
                                        let slot = self.declare_binding(env, s.local.name.as_str());
                                        if matches!(
                                            source_str,
                                            "path" | "node:path" | "path/win32" | "node:path/win32"
                                        ) {
                                            self.slots[slot.0].assign(Val::PathModule, false);
                                        } else if matches!(
                                            source_str,
                                            "path/posix" | "node:path/posix"
                                        ) {
                                            self.slots[slot.0].assign(Val::PathPosixModule, false);
                                        } else if source_str == "electron" {
                                            self.slots[slot.0].assign(Val::ElectronModule, false);
                                        } else if matches!(source_str, "module" | "node:module") {
                                            self.slots[slot.0].assign(Val::NodeModuleModule, false);
                                        } else if matches!(source_str, "events" | "node:events") {
                                            self.slots[slot.0].assign(Val::EventEmitterCtor, false);
                                        }
                                    }
                                }
                                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                    let slot = self.declare_binding(env, s.local.name.as_str());
                                    if let Some(ref info) = loaded_info {
                                        let ns_val = self.esm_namespace_val_of(info);
                                        self.slots[slot.0].assign(ns_val, false);
                                    } else if matches!(
                                        source_str,
                                        "path" | "node:path" | "path/win32" | "node:path/win32"
                                    ) {
                                        self.slots[slot.0].assign(Val::PathModule, false);
                                    } else if matches!(source_str, "path/posix" | "node:path/posix")
                                    {
                                        self.slots[slot.0].assign(Val::PathPosixModule, false);
                                    } else if source_str == "electron" {
                                        self.slots[slot.0].assign(Val::ElectronModule, false);
                                    } else if matches!(source_str, "module" | "node:module") {
                                        self.slots[slot.0].assign(Val::NodeModuleModule, false);
                                    } else if matches!(source_str, "events" | "node:events") {
                                        self.slots[slot.0].assign(Val::EventEmitterCtor, false);
                                    }
                                }
                            }
                        }
                    }
                }
                Statement::ExportFromDeclaration(exp) => {
                    let source_str = exp.source.value.as_str().unwrap_or("");
                    if !is_node_builtin_specifier(source_str) {
                        let cur_dir = self.main_dir.clone();
                        if let Some(info) =
                            self.load_archive_module_from(&cur_dir, source_str, true)
                        {
                            if let Some(esm_obj) = self.current_esm_exports {
                                for sp in &exp.specifiers {
                                    let local_name = sp.local.name().as_str();
                                    let exp_name = sp.exported.name().as_str();
                                    if info.is_esm {
                                        let origin = self.objects[info.esm_exports_obj.0]
                                            .export_origins
                                            .get(local_name)
                                            .cloned()
                                            .flatten()
                                            .unwrap_or_else(|| {
                                                (info.module_rel.clone(), local_name.to_owned())
                                            });
                                        let live_slot =
                                            info.esm_export_slots.get(local_name).copied();
                                        let v = self.eval_member_read(
                                            Val::Obj(info.esm_exports_obj),
                                            Some(local_name),
                                        );
                                        self.record_esm_explicit_export(
                                            esm_obj, exp_name, origin, live_slot, v,
                                        );
                                    } else {
                                        let cjs_val = self.live_cjs_exports(&info);
                                        let v = if local_name == "default" {
                                            cjs_val
                                        } else {
                                            self.eval_member_read(cjs_val, Some(local_name))
                                        };
                                        let origin =
                                            (info.module_rel.clone(), local_name.to_owned());
                                        self.record_esm_explicit_export(
                                            esm_obj, exp_name, origin, None, v,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                Statement::ExportAllDeclaration(exp) => {
                    let source_str = exp.source.value.as_str().unwrap_or("");
                    if !is_node_builtin_specifier(source_str) {
                        let cur_dir = self.main_dir.clone();
                        if let Some(info) =
                            self.load_archive_module_from(&cur_dir, source_str, true)
                        {
                            if let Some(esm_obj) = self.current_esm_exports {
                                if let Some(alias) = &exp.exported {
                                    let ns_val = self.esm_namespace_val_of(&info);
                                    let name = alias.name().as_str().to_owned();
                                    let origin = (self.current_file_rel.clone(), name.clone());
                                    self.record_esm_explicit_export(
                                        esm_obj, &name, origin, None, ns_val,
                                    );
                                } else {
                                    self.apply_esm_star_export(esm_obj, &info);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // Second pass: pre-register hoisted `FunctionDeclaration` slots as `Val::Fn(FnId)` with
        // their outer-scope returned slots so calls appearing BEFORE a hoisted `function getReg()`
        // still preserve receiver provenance without disturbing source-order evaluation of bodies.
        for stmt in stmts {
            match stmt {
                Statement::FunctionDeclaration(f) => self.predeclare_hoisted_fn(f, env),
                Statement::ExportDeclaration(exp) => {
                    if let Declaration::FunctionDeclaration(f) = &exp.declaration {
                        self.predeclare_hoisted_fn(f, env);
                    }
                }
                Statement::ExportDefaultDeclaration(exp) => {
                    if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &exp.declaration {
                        self.predeclare_hoisted_fn(f, env);
                    }
                }
                _ => {}
            }
        }
    }

    fn eval_stmts(&mut self, stmts: &[Statement<'_>], env: EnvId) -> StmtFlow {
        self.predeclare_stmts(stmts, env);
        let mut flow = StmtFlow::default();
        for stmt in stmts {
            if flow.always_abrupt {
                // Hoisted function declarations remain callable before an earlier `return`/`throw`.
                if let Statement::FunctionDeclaration(f) = stmt {
                    self.eval_fn_decl(f, env);
                }
                continue;
            }
            let sf = self.eval_stmt(stmt, env);
            if sf.always_abrupt {
                flow = sf;
            }
        }
        flow
    }

    fn bind_pattern(&mut self, pat: &BindingPattern<'_>, val: Val, env: EnvId) {
        let weak = self.branch_depth > 0;
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                let slot = self.declare_binding(env, id.name.as_str());
                self.slots[slot.0].assign(val, weak);
            }
            BindingPattern::AssignmentPattern(ap) => {
                if is_definitely_defined(&val) {
                    self.bind_pattern(&ap.left, val, env);
                } else if matches!(val, Val::Absent | Val::Nullish) {
                    let default_val = self.eval_expr(&ap.right, env);
                    self.bind_pattern(&ap.left, default_val, env);
                } else {
                    self.branch_depth += 1;
                    let default_val = self.eval_expr(&ap.right, env);
                    self.branch_depth -= 1;
                    let effective = val.join_branch(&default_val);
                    self.bind_pattern(&ap.left, effective, env);
                }
            }
            BindingPattern::ObjectPattern(obj_pat) => {
                let mut excluded_keys: HashSet<String> = HashSet::new();
                let mut had_unknown_key = false;
                for prop in &obj_pat.properties {
                    let key_name = self.eval_property_key(&prop.key, env);
                    match &key_name {
                        Some(k) => {
                            excluded_keys.insert(k.clone());
                        }
                        None => {
                            had_unknown_key = true;
                        }
                    }
                    let prop_val = self.eval_member_read(val.clone(), key_name.as_deref());
                    self.bind_pattern(&prop.value, prop_val, env);
                }
                if let Some(rest) = &obj_pat.rest {
                    // ECMAScript object rest copies all remaining OWN enumerable properties
                    // (excluding destructured keys) — NEVER drop tracked object aliases to Unknown!
                    let rest_val = match &val {
                        Val::Obj(src_id) => {
                            let src_tainted = self.objects[src_id.0].tainted;
                            let mut rest_state = ObjState::empty(None);
                            if src_tainted || had_unknown_key {
                                rest_state.tainted = true;
                                rest_state.preload = PathLattice::Unknown;
                                rest_state.web_prefs = Val::Unknown;
                                let mut kids = Vec::new();
                                self.collect_obj_descendants(*src_id, false, &mut kids);
                                rest_state.nested_objs = kids;
                            } else {
                                if !excluded_keys.contains("preload") {
                                    rest_state.preload =
                                        self.resolve_obj_own_preload(*src_id, false);
                                }
                                if !excluded_keys.contains("webPreferences") {
                                    let wp = self.resolve_obj_own_web_prefs(*src_id, false);
                                    rest_state.record_nested(&wp);
                                    rest_state.web_prefs = wp;
                                }
                                let src_props = self.objects[src_id.0].props.clone();
                                for (k, v) in src_props {
                                    if !excluded_keys.contains(&k) {
                                        rest_state.record_nested(&v);
                                        rest_state.props.insert(k, v);
                                    }
                                }
                            }
                            rest_state.finalize_fresh();
                            Val::Obj(self.alloc_obj(rest_state))
                        }
                        Val::MaybeObjs(ids) => {
                            let mut all = Vec::new();
                            for &id in ids {
                                self.collect_obj_descendants(id, true, &mut all);
                            }
                            if all.is_empty() {
                                Val::Unknown
                            } else {
                                Val::MaybeObjs(all)
                            }
                        }
                        _ => Val::Unknown,
                    };
                    self.bind_pattern(&rest.argument, rest_val, env);
                }
            }
            BindingPattern::ArrayPattern(arr_pat) => {
                self.check_destructured_iterable(&val);
                for (idx, el_opt) in arr_pat.elements.iter().enumerate() {
                    if let Some(el) = el_opt {
                        let elem_val = self.iteration_element(&val, idx);
                        self.bind_pattern(el, elem_val, env);
                    }
                }
                if let Some(rest) = &arr_pat.rest {
                    // Preserve remaining array elements in a fresh shifted array object (or
                    // `MaybeObjs` when spread/tainted) so `rest[0].preload = ...` NEVER escapes!
                    let skip = arr_pat.elements.len();
                    let rest_val = match &val {
                        Val::Obj(src_id) => {
                            if self.objects[src_id.0].tainted {
                                let mut all = Vec::new();
                                self.collect_obj_descendants(*src_id, false, &mut all);
                                if all.is_empty() {
                                    Val::Unknown
                                } else {
                                    Val::MaybeObjs(all)
                                }
                            } else {
                                let mut rest_state = ObjState::empty(None);
                                rest_state.array_len = self.objects[src_id.0]
                                    .array_len
                                    .map(|n| n.saturating_sub(skip));
                                let src_props = self.objects[src_id.0].props.clone();
                                for (k, v) in src_props {
                                    if let Ok(n) = k.parse::<usize>() {
                                        if n >= skip {
                                            rest_state.record_nested(&v);
                                            rest_state.props.insert((n - skip).to_string(), v);
                                        }
                                    }
                                }
                                rest_state.finalize_fresh();
                                Val::Obj(self.alloc_obj(rest_state))
                            }
                        }
                        Val::MaybeObjs(ids) => {
                            let mut all = Vec::new();
                            for &id in ids {
                                self.collect_obj_descendants(id, true, &mut all);
                            }
                            if all.is_empty() {
                                Val::Unknown
                            } else {
                                Val::MaybeObjs(all)
                            }
                        }
                        _ => Val::Unknown,
                    };
                    self.bind_pattern(&rest.argument, rest_val, env);
                }
            }
        }
    }

    fn eval_var_decl(&mut self, vd: &VariableDeclaration<'_>, env: EnvId) {
        let target_env = if vd.kind == VariableDeclarationKind::Var {
            self.var_env_of(env)
        } else {
            env
        };
        for decl in &vd.declarations {
            if let Some(init) = &decl.init {
                let v = self.eval_expr(init, env);
                if let BindingPattern::BindingIdentifier(id) = &decl.id {
                    let slot = self.declare_binding(target_env, id.name.as_str());
                    self.record_local_slot_expr(slot, init, &v, env);
                }
                self.bind_pattern(&decl.id, v, target_env);
            } else {
                self.predeclare_bindings_in_pattern(&decl.id, target_env);
            }
        }
    }

    /// Evaluate an expression inside its own isolated synthetic `FnId` (with snapshot/restore of
    /// enclosing state) so lazy initializers (parameter defaults, destructuring defaults, class
    /// instance fields) NEVER fabricate phantom windows or side effects until actually triggered!
    fn capture_isolated_expr_fn(&mut self, expr: &Expression<'_>, env: EnvId) -> FnId {
        self.capture_isolated_expr_fn_with_deferred(expr, env).0
    }

    fn capture_isolated_expr_fn_with_deferred(
        &mut self,
        expr: &Expression<'_>,
        env: EnvId,
    ) -> (FnId, DeferredVal) {
        let snap = self.take_snapshot();
        let start_obj_count = self.objects.len();
        let start_slot_count = self.slots.len();
        self.fn_ret_stack.push((
            start_obj_count,
            start_slot_count,
            HashMap::new(),
            Vec::new(),
            FnRetInfo::default(),
        ));
        let saved_bd = std::mem::replace(&mut self.branch_depth, 0);
        let def_snap = self.snapshot_deferred_expr(expr, env);
        self.branch_depth = saved_bd;
        let mut info = self
            .fn_ret_stack
            .pop()
            .map(|(_, _, _, _, i)| i)
            .unwrap_or_default();
        info.body_effect = self.diff_and_restore_snapshot(snap);
        info.body_evaluated = true;
        let fid = FnId(self.fns.len());
        self.fns.push(info);
        (fid, def_snap)
    }

    fn collect_param_pattern_effects(
        &mut self,
        pat: &BindingPattern<'_>,
        env: EnvId,
        param_idx: usize,
        prop_path: Option<Vec<String>>,
        pattern_effects: &mut Vec<ParamPatternEffect>,
    ) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                let slot = self.declare_binding(env, id.name.as_str());
                self.slots[slot.0].init_param();
            }
            BindingPattern::AssignmentPattern(ap) => {
                let def_fid = self.capture_isolated_expr_fn(&ap.right, env);
                pattern_effects.push(ParamPatternEffect {
                    param_idx,
                    prop_path: prop_path.clone(),
                    effect: BindingEffect::Default(def_fid),
                });
                self.collect_param_pattern_effects(
                    &ap.left,
                    env,
                    param_idx,
                    prop_path,
                    pattern_effects,
                );
            }
            BindingPattern::ObjectPattern(obj_pat) => {
                for prop in &obj_pat.properties {
                    let next_path = prop_path.as_ref().and_then(|base| {
                        let kn = prop
                            .key
                            .static_name()
                            .and_then(|n| n.as_str().map(str::to_owned))
                            .or_else(|| prop.key.as_expression().and_then(static_string_expr))?;
                        let mut p = base.clone();
                        p.push(kn);
                        Some(p)
                    });
                    self.collect_param_pattern_effects(
                        &prop.value,
                        env,
                        param_idx,
                        next_path,
                        pattern_effects,
                    );
                }
                if let Some(rest) = &obj_pat.rest {
                    self.collect_param_pattern_effects(
                        &rest.argument,
                        env,
                        param_idx,
                        None,
                        pattern_effects,
                    );
                }
            }
            BindingPattern::ArrayPattern(arr_pat) => {
                pattern_effects.push(ParamPatternEffect {
                    param_idx,
                    prop_path: prop_path.clone(),
                    effect: BindingEffect::Iterate,
                });
                for (i, el_opt) in arr_pat.elements.iter().enumerate() {
                    if let Some(el) = el_opt {
                        let next_path = prop_path.as_ref().map(|base| {
                            let mut p = base.clone();
                            p.push(i.to_string());
                            p
                        });
                        self.collect_param_pattern_effects(
                            el,
                            env,
                            param_idx,
                            next_path,
                            pattern_effects,
                        );
                    }
                }
                if let Some(rest) = &arr_pat.rest {
                    self.collect_param_pattern_effects(
                        &rest.argument,
                        env,
                        param_idx,
                        None,
                        pattern_effects,
                    );
                }
            }
        }
    }

    fn eval_function_body(
        &mut self,
        params: &FormalParameters<'_>,
        body: &FunctionBody<'_>,
        parent_env: EnvId,
        existing_fn_id: Option<FnId>,
        is_generator: bool,
    ) -> FnId {
        let fn_env = self.new_fn_env(parent_env);
        let start_obj_count = self.objects.len();
        let start_slot_count = self.slots.len();
        self.fn_ret_stack.push((
            start_obj_count,
            start_slot_count,
            HashMap::new(),
            Vec::new(),
            FnRetInfo::default(),
        ));
        self.deferred_depth += 1;

        let mut param_default_fns: Vec<(usize, FnId)> = Vec::new();
        let mut param_pattern_effects: Vec<ParamPatternEffect> = Vec::new();
        for (idx, param) in params.items.iter().enumerate() {
            if let Some(init) = &param.initializer {
                let def_fid = self.capture_isolated_expr_fn(init, fn_env);
                param_default_fns.push((idx, def_fid));
            }
            self.collect_param_pattern_effects(
                &param.pattern,
                fn_env,
                idx,
                Some(Vec::new()),
                &mut param_pattern_effects,
            );
        }
        if let Some(rest) = &params.rest {
            self.collect_param_pattern_effects(
                &rest.rest.argument,
                fn_env,
                params.items.len(),
                None,
                &mut param_pattern_effects,
            );
        }

        let body_snap = self.take_snapshot();
        let saved_bd = std::mem::replace(&mut self.branch_depth, 0);
        let mut generator_segments: Vec<FnId> = Vec::new();
        let mut generator_has_nested_yield = false;
        if is_generator {
            // Split top-level `yield` points into ordered execution segments so `.next()` steps
            // ONLY up to the matching `yield`, while `.return()` / `.throw()` before the first
            // `.next()` executes ZERO body statements!
            let has_top_yield = body.statements.iter().any(Self::stmt_is_top_level_yield);
            let has_nested_yield = body
                .statements
                .iter()
                .any(|s| !Self::stmt_is_top_level_yield(s) && Self::stmt_contains_yield(s));
            if has_nested_yield {
                generator_has_nested_yield = true;
                let _ = self.eval_stmts(&body.statements, fn_env);
            } else if has_top_yield {
                self.predeclare_stmts(&body.statements, fn_env);
                let mut cur_start = 0usize;
                let mut seg_slices: Vec<(usize, usize, bool)> = Vec::new();
                for (si, st) in body.statements.iter().enumerate() {
                    if Self::stmt_is_top_level_yield(st) {
                        seg_slices.push((cur_start, si + 1, true));
                        cur_start = si + 1;
                    }
                }
                if cur_start < body.statements.len() {
                    seg_slices.push((cur_start, body.statements.len(), false));
                }
                for (seg_start, seg_end, ends_with_yield) in seg_slices {
                    let seg_obj_start = self.objects.len();
                    let seg_slot_start = self.slots.len();
                    let seg_snap = self.take_snapshot();
                    self.fn_ret_stack.push((
                        seg_obj_start,
                        seg_slot_start,
                        HashMap::new(),
                        Vec::new(),
                        FnRetInfo::default(),
                    ));
                    let mut seg_flow = StmtFlow::default();
                    for st in &body.statements[seg_start..seg_end] {
                        if seg_flow.always_abrupt {
                            if let Statement::FunctionDeclaration(f) = st {
                                self.eval_fn_decl(f, fn_env);
                            }
                            continue;
                        }
                        let sf = self.eval_stmt(st, fn_env);
                        if sf.always_abrupt {
                            seg_flow = sf;
                        }
                    }
                    let mut seg_info = self
                        .fn_ret_stack
                        .pop()
                        .map(|(_, _, _, _, i)| i)
                        .unwrap_or_default();
                    seg_info.body_effect = self.diff_and_restore_snapshot(seg_snap);
                    seg_info.body_evaluated = true;
                    // Apply segment's local state mutations to `fn_env` so subsequent segments
                    // observe bindings initialized before `yield`, while outer `body_snap` still
                    // restores everything cleanly when `eval_function_body` exits!
                    self.apply_state_effect(&seg_info.body_effect);
                    let _ = ends_with_yield;
                    let sfid = FnId(self.fns.len());
                    self.fns.push(seg_info);
                    generator_segments.push(sfid);
                    if seg_flow.always_exits_fn || seg_flow.always_throws {
                        // Generator unconditionally terminated (`return` / `throw`) in this
                        // segment; no subsequent `yield` segment can ever execute!
                        for st in &body.statements[seg_end..] {
                            if let Statement::FunctionDeclaration(f) = st {
                                self.eval_fn_decl(f, fn_env);
                            }
                        }
                        break;
                    }
                }
            } else {
                let _ = self.eval_stmts(&body.statements, fn_env);
            }
        } else {
            let _ = self.eval_stmts(&body.statements, fn_env);
        }
        self.branch_depth = saved_bd;
        let body_effect = self.diff_and_restore_snapshot(body_snap);

        self.deferred_depth -= 1;
        let mut info = self
            .fn_ret_stack
            .pop()
            .map(|(_, _, _, _, i)| i)
            .unwrap_or_default();
        info.param_has_default = params
            .items
            .iter()
            .map(|p| p.initializer.is_some())
            .collect();
        info.param_has_pattern_effect = params
            .items
            .iter()
            .map(|p| pattern_has_deferred_effect(&p.pattern))
            .collect();
        info.param_default_fns = param_default_fns;
        info.param_pattern_effects = param_pattern_effects;
        info.body_effect = body_effect;
        info.is_generator = is_generator;
        info.generator_segments = generator_segments;
        info.generator_has_nested_yield = generator_has_nested_yield;
        info.body_evaluated = true;
        if let Some(fid) = existing_fn_id {
            self.fns[fid.0] = info;
            fid
        } else {
            let fid = FnId(self.fns.len());
            self.fns.push(info);
            fid
        }
    }

    fn eval_arrow(&mut self, arrow: &ArrowFunctionExpression<'_>, parent_env: EnvId) -> FnId {
        let fn_env = self.new_fn_env(parent_env);
        let start_obj_count = self.objects.len();
        let start_slot_count = self.slots.len();
        self.fn_ret_stack.push((
            start_obj_count,
            start_slot_count,
            HashMap::new(),
            Vec::new(),
            FnRetInfo::default(),
        ));
        self.deferred_depth += 1;

        let mut param_default_fns: Vec<(usize, FnId)> = Vec::new();
        let mut param_pattern_effects: Vec<ParamPatternEffect> = Vec::new();
        for (idx, param) in arrow.params.items.iter().enumerate() {
            if let Some(init) = &param.initializer {
                let def_fid = self.capture_isolated_expr_fn(init, fn_env);
                param_default_fns.push((idx, def_fid));
            }
            self.collect_param_pattern_effects(
                &param.pattern,
                fn_env,
                idx,
                Some(Vec::new()),
                &mut param_pattern_effects,
            );
        }
        if let Some(rest) = &arrow.params.rest {
            self.collect_param_pattern_effects(
                &rest.rest.argument,
                fn_env,
                arrow.params.items.len(),
                None,
                &mut param_pattern_effects,
            );
        }

        let body_snap = self.take_snapshot();
        let saved_bd = std::mem::replace(&mut self.branch_depth, 0);
        match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => {
                let _ = self.eval_stmts(&body.statements, fn_env);
            }
            other => {
                if let Some(e) = other.as_expression() {
                    let v = self.eval_expr(e, fn_env);
                    self.record_return_expr(e, v, fn_env);
                }
            }
        }
        self.branch_depth = saved_bd;
        let body_effect = self.diff_and_restore_snapshot(body_snap);

        self.deferred_depth -= 1;
        let mut info = self
            .fn_ret_stack
            .pop()
            .map(|(_, _, _, _, i)| i)
            .unwrap_or_default();
        info.param_has_default = arrow
            .params
            .items
            .iter()
            .map(|p| p.initializer.is_some())
            .collect();
        info.param_has_pattern_effect = arrow
            .params
            .items
            .iter()
            .map(|p| pattern_has_deferred_effect(&p.pattern))
            .collect();
        info.param_default_fns = param_default_fns;
        info.param_pattern_effects = param_pattern_effects;
        info.body_effect = body_effect;
        info.body_evaluated = true;
        let fid = FnId(self.fns.len());
        self.fns.push(info);
        fid
    }

    fn expr_contains_yield(expr: &Expression<'_>) -> bool {
        match unwrap_paren(expr) {
            Expression::YieldExpression(_) => true,
            Expression::FunctionExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::ClassExpression(_) => false,
            Expression::CallExpression(c) => {
                Self::expr_contains_yield(&c.callee)
                    || c.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => Self::expr_contains_yield(&sp.argument),
                        other => other.as_expression().is_some_and(Self::expr_contains_yield),
                    })
            }
            Expression::NewExpression(n) => {
                Self::expr_contains_yield(&n.callee)
                    || n.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => Self::expr_contains_yield(&sp.argument),
                        other => other.as_expression().is_some_and(Self::expr_contains_yield),
                    })
            }
            Expression::SequenceExpression(s) => {
                s.expressions.iter().any(Self::expr_contains_yield)
            }
            Expression::BinaryExpression(b) => {
                Self::expr_contains_yield(&b.left) || Self::expr_contains_yield(&b.right)
            }
            Expression::LogicalExpression(l) => {
                Self::expr_contains_yield(&l.left) || Self::expr_contains_yield(&l.right)
            }
            Expression::ConditionalExpression(c) => {
                Self::expr_contains_yield(&c.test)
                    || Self::expr_contains_yield(&c.consequent)
                    || Self::expr_contains_yield(&c.alternate)
            }
            Expression::UnaryExpression(u) => Self::expr_contains_yield(&u.argument),
            Expression::AssignmentExpression(a) => Self::expr_contains_yield(&a.right),
            Expression::AwaitExpression(a) => Self::expr_contains_yield(&a.argument),
            Expression::ArrayExpression(a) => a.elements.iter().any(|el| match el {
                ArrayExpressionElement::SpreadElement(sp) => {
                    Self::expr_contains_yield(&sp.argument)
                }
                ArrayExpressionElement::Elision(_) => false,
                other => other.as_expression().is_some_and(Self::expr_contains_yield),
            }),
            Expression::ObjectExpression(o) => o.properties.iter().any(|pk| match pk {
                ObjectPropertyKind::SpreadProperty(sp) => Self::expr_contains_yield(&sp.argument),
                ObjectPropertyKind::ObjectProperty(p) => {
                    p.key.as_expression().is_some_and(Self::expr_contains_yield)
                        || Self::expr_contains_yield(&p.value)
                }
            }),
            Expression::TemplateLiteral(t) => t.expressions.iter().any(Self::expr_contains_yield),
            Expression::StaticMemberExpression(m) => Self::expr_contains_yield(&m.object),
            Expression::ComputedMemberExpression(m) => {
                Self::expr_contains_yield(&m.object) || Self::expr_contains_yield(&m.expression)
            }
            _ => false,
        }
    }

    fn stmt_contains_yield(stmt: &Statement<'_>) -> bool {
        match stmt {
            Statement::FunctionDeclaration(_) | Statement::ClassDeclaration(_) => false,
            Statement::ExpressionStatement(es) => Self::expr_contains_yield(&es.expression),
            Statement::VariableDeclaration(vd) => vd
                .declarations
                .iter()
                .any(|d| d.init.as_ref().is_some_and(Self::expr_contains_yield)),
            Statement::ReturnStatement(r) => {
                r.argument.as_ref().is_some_and(Self::expr_contains_yield)
            }
            Statement::ThrowStatement(t) => Self::expr_contains_yield(&t.argument),
            Statement::BlockStatement(b) => b.body.iter().any(Self::stmt_contains_yield),
            Statement::IfStatement(ifs) => {
                Self::expr_contains_yield(&ifs.test)
                    || Self::stmt_contains_yield(&ifs.consequent)
                    || ifs
                        .alternate
                        .as_ref()
                        .is_some_and(Self::stmt_contains_yield)
            }
            Statement::WhileStatement(w) => {
                Self::expr_contains_yield(&w.test) || Self::stmt_contains_yield(&w.body)
            }
            Statement::DoWhileStatement(w) => {
                Self::stmt_contains_yield(&w.body) || Self::expr_contains_yield(&w.test)
            }
            Statement::ForStatement(f) => {
                f.test.as_ref().is_some_and(Self::expr_contains_yield)
                    || f.update.as_ref().is_some_and(Self::expr_contains_yield)
                    || Self::stmt_contains_yield(&f.body)
            }
            Statement::ForInStatement(f) => {
                Self::expr_contains_yield(&f.right) || Self::stmt_contains_yield(&f.body)
            }
            Statement::ForOfStatement(f) => {
                Self::expr_contains_yield(&f.right) || Self::stmt_contains_yield(&f.body)
            }
            Statement::SwitchStatement(sw) => {
                Self::expr_contains_yield(&sw.discriminant)
                    || sw.cases.iter().any(|c| {
                        c.test.as_ref().is_some_and(Self::expr_contains_yield)
                            || c.consequent.iter().any(Self::stmt_contains_yield)
                    })
            }
            Statement::TryStatement(t) => {
                t.block.body.iter().any(Self::stmt_contains_yield)
                    || t.handler
                        .as_ref()
                        .is_some_and(|h| h.body.body.iter().any(Self::stmt_contains_yield))
                    || t.finalizer
                        .as_ref()
                        .is_some_and(|fin| fin.body.iter().any(Self::stmt_contains_yield))
            }
            Statement::LabeledStatement(l) => Self::stmt_contains_yield(&l.body),
            _ => false,
        }
    }

    fn stmt_is_top_level_yield(stmt: &Statement<'_>) -> bool {
        match stmt {
            Statement::ExpressionStatement(es) => match unwrap_paren(&es.expression) {
                Expression::YieldExpression(y) => {
                    !y.delegate && !y.argument.as_ref().is_some_and(Self::expr_contains_yield)
                }
                _ => false,
            },
            Statement::VariableDeclaration(vd) if vd.declarations.len() == 1 => {
                vd.declarations[0].init.as_ref().is_some_and(|init| {
                    matches!(
                        unwrap_paren(init),
                        Expression::YieldExpression(y)
                            if !y.delegate
                                && !y.argument.as_ref().is_some_and(Self::expr_contains_yield)
                    )
                })
            }
            _ => false,
        }
    }

    fn expr_may_throw(expr: &Expression<'_>) -> bool {
        match unwrap_paren(expr) {
            Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::FunctionExpression(_)
            | Expression::ArrowFunctionExpression(_) => false,
            Expression::TemplateLiteral(t) => t.expressions.iter().any(Self::expr_may_throw),
            Expression::UnaryExpression(u) => {
                matches!(u.operator, UnaryOperator::Delete) || Self::expr_may_throw(&u.argument)
            }
            Expression::BinaryExpression(b) => {
                Self::expr_may_throw(&b.left) || Self::expr_may_throw(&b.right)
            }
            Expression::LogicalExpression(l) => {
                Self::expr_may_throw(&l.left) || Self::expr_may_throw(&l.right)
            }
            Expression::ConditionalExpression(c) => {
                Self::expr_may_throw(&c.test)
                    || Self::expr_may_throw(&c.consequent)
                    || Self::expr_may_throw(&c.alternate)
            }
            Expression::ArrayExpression(a) => a.elements.iter().any(|el| match el {
                ArrayExpressionElement::Elision(_) => false,
                ArrayExpressionElement::SpreadElement(_) => true,
                other => other.as_expression().is_some_and(Self::expr_may_throw),
            }),
            Expression::ObjectExpression(o) => o.properties.iter().any(|pk| match pk {
                ObjectPropertyKind::SpreadProperty(_) => true,
                ObjectPropertyKind::ObjectProperty(p) => {
                    p.key.as_expression().is_some() || Self::expr_may_throw(&p.value)
                }
            }),
            _ => true,
        }
    }

    fn stmt_may_throw(stmt: &Statement<'_>) -> bool {
        match stmt {
            Statement::EmptyStatement(_)
            | Statement::DebuggerStatement(_)
            | Statement::FunctionDeclaration(_)
            | Statement::BreakStatement(_)
            | Statement::ContinueStatement(_) => false,
            Statement::VariableDeclaration(vd) => vd.declarations.iter().any(|d| {
                !matches!(&d.id, BindingPattern::BindingIdentifier(_))
                    || d.init.as_ref().is_some_and(Self::expr_may_throw)
            }),
            Statement::ExpressionStatement(es) => Self::expr_may_throw(&es.expression),
            Statement::ReturnStatement(r) => r.argument.as_ref().is_some_and(Self::expr_may_throw),
            Statement::BlockStatement(b) => Self::stmts_may_throw(&b.body),
            Statement::IfStatement(ifs) => {
                Self::expr_may_throw(&ifs.test)
                    || Self::stmt_may_throw(&ifs.consequent)
                    || ifs.alternate.as_ref().is_some_and(Self::stmt_may_throw)
            }
            _ => true,
        }
    }

    fn stmts_may_throw(stmts: &[Statement<'_>]) -> bool {
        stmts.iter().any(Self::stmt_may_throw)
    }

    fn static_expr_truthiness(&self, expr: &Expression<'_>, env: EnvId) -> Option<bool> {
        match unwrap_paren(expr) {
            Expression::BooleanLiteral(b) => Some(b.value),
            Expression::NullLiteral(_) => Some(false),
            Expression::NumericLiteral(n) => Some(n.value != 0.0 && !n.value.is_nan()),
            Expression::StringLiteral(s) => s.value.as_str().map(|v| !v.is_empty()),
            Expression::Identifier(id)
                if id.name.as_str() == "undefined"
                    && self.lookup_slot(env, "undefined").is_none() =>
            {
                Some(false)
            }
            Expression::UnaryExpression(u) => match u.operator {
                UnaryOperator::LogicalNot => {
                    self.static_expr_truthiness(&u.argument, env).map(|b| !b)
                }
                UnaryOperator::Void => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    fn eval_fn_decl(&mut self, f: &Function<'_>, env: EnvId) {
        if let Some(body) = &f.body {
            let existing = f.id.as_ref().and_then(|id| {
                self.lookup_slot(env, id.name.as_str()).and_then(|slot| {
                    match self.slots[slot.0].current {
                        Val::Fn(fid) => Some(fid),
                        _ => None,
                    }
                })
            });
            let fn_id = self.eval_function_body(&f.params, body, env, existing, f.generator);
            if let Some(id) = &f.id {
                let slot = self.declare_binding(env, id.name.as_str());
                self.slots[slot.0].assign(Val::Fn(fn_id), self.branch_depth > 0);
            }
        }
    }

    fn eval_stmt(&mut self, stmt: &Statement<'_>, env: EnvId) -> StmtFlow {
        match stmt {
            Statement::BlockStatement(b) => {
                let child = self.new_child_env(env);
                self.eval_stmts(&b.body, child)
            }
            Statement::VariableDeclaration(vd) => {
                self.eval_var_decl(vd, env);
                StmtFlow::default()
            }
            Statement::ExpressionStatement(es) => {
                let _ = self.eval_expr(&es.expression, env);
                StmtFlow::default()
            }
            Statement::FunctionDeclaration(f) => {
                self.eval_fn_decl(f, env);
                StmtFlow::default()
            }
            Statement::ClassDeclaration(c) => {
                let val = self.eval_class(c, env);
                if let Some(id) = &c.id {
                    let slot = self.declare_binding(env, id.name.as_str());
                    self.slots[slot.0].assign(val, self.branch_depth > 0);
                }
                StmtFlow::default()
            }
            Statement::IfStatement(ifs) => {
                if let Some(truthy) = self.static_expr_truthiness(&ifs.test, env) {
                    let _ = self.eval_expr(&ifs.test, env);
                    return if truthy {
                        self.eval_stmt(&ifs.consequent, env)
                    } else if let Some(alt) = &ifs.alternate {
                        self.eval_stmt(alt, env)
                    } else {
                        StmtFlow::default()
                    };
                }
                let _ = self.eval_expr(&ifs.test, env);
                self.branch_depth += 1;
                let cf = self.eval_stmt(&ifs.consequent, env);
                let af = if let Some(alt) = &ifs.alternate {
                    self.eval_stmt(alt, env)
                } else {
                    StmtFlow::default()
                };
                self.branch_depth -= 1;
                StmtFlow {
                    always_exits_fn: cf.always_exits_fn && af.always_exits_fn,
                    always_abrupt: cf.always_abrupt && af.always_abrupt,
                    always_throws: cf.always_throws && af.always_throws,
                    break_target: if cf.break_target == af.break_target {
                        cf.break_target
                    } else {
                        None
                    },
                    continue_target: if cf.continue_target == af.continue_target {
                        cf.continue_target
                    } else {
                        None
                    },
                }
            }
            Statement::SwitchStatement(sw) => {
                let disc_const = Self::static_switch_const(&sw.discriminant);
                let _ = self.eval_expr(&sw.discriminant, env);
                let child = self.new_child_env(env);
                if let Some(ref dc) = disc_const {
                    let mut matched_idx: Option<usize> = None;
                    let mut default_idx: Option<usize> = None;
                    let mut all_prior_const = true;
                    for (ci, case) in sw.cases.iter().enumerate() {
                        match &case.test {
                            Some(t) => {
                                if let Some(tc) = Self::static_switch_const(t) {
                                    if &tc == dc {
                                        matched_idx = Some(ci);
                                        break;
                                    }
                                } else {
                                    all_prior_const = false;
                                    break;
                                }
                            }
                            None => {
                                default_idx = Some(ci);
                            }
                        }
                    }
                    let start_idx =
                        matched_idx.or_else(|| if all_prior_const { default_idx } else { None });
                    if let Some(si) = start_idx {
                        let mut flow = StmtFlow::default();
                        for case in &sw.cases[si..] {
                            let cf = self.eval_stmts(&case.consequent, child);
                            if cf.always_abrupt {
                                flow = cf;
                                break;
                            }
                        }
                        if flow.always_abrupt
                            && !flow.always_exits_fn
                            && !flow.always_throws
                            && flow.break_target == Some(None)
                        {
                            flow = StmtFlow::default();
                        }
                        return flow;
                    } else if all_prior_const {
                        // Static constant discriminant matched NO case and there is NO `default`.
                        return StmtFlow::default();
                    }
                }
                self.branch_depth += 1;
                for case in &sw.cases {
                    if let Some(test) = &case.test {
                        let _ = self.eval_expr(test, child);
                    }
                    let _ = self.eval_stmts(&case.consequent, child);
                }
                self.branch_depth -= 1;
                StmtFlow::default()
            }
            Statement::ForStatement(f) => {
                let child = self.new_child_env(env);
                if let Some(init) = &f.init {
                    match init {
                        ForStatementInit::VariableDeclaration(vd) => self.eval_var_decl(vd, child),
                        other => {
                            if let Some(e) = other.as_expression() {
                                let _ = self.eval_expr(e, child);
                            }
                        }
                    }
                }
                let test_truthy = match &f.test {
                    None => Some(true),
                    Some(test) => self.static_expr_truthiness(test, child),
                };
                if test_truthy == Some(false) {
                    if let Some(test) = &f.test {
                        let _ = self.eval_expr(test, child);
                    }
                    return StmtFlow::default();
                }
                self.branch_depth += 1;
                if let Some(test) = &f.test {
                    let _ = self.eval_expr(test, child);
                }
                let bf = self.eval_stmt(&f.body, child);
                if let Some(update) = &f.update {
                    let _ = self.eval_expr(update, child);
                }
                self.branch_depth -= 1;
                if test_truthy == Some(true) {
                    Self::propagate_loop_body_flow(bf)
                } else {
                    StmtFlow::default()
                }
            }
            Statement::ForInStatement(f) => {
                let child = self.new_child_env(env);
                let rhs = self.eval_expr(&f.right, child);
                if let Val::Obj(id) = rhs {
                    if !self.objects[id.0].nested_objs.is_empty() {
                        self.taint_obj(id);
                    }
                }
                self.branch_depth += 1;
                match &f.left {
                    ForStatementLeft::VariableDeclaration(vd) => {
                        let target_env = if vd.kind == VariableDeclarationKind::Var {
                            self.var_env_of(child)
                        } else {
                            child
                        };
                        for decl in &vd.declarations {
                            self.bind_pattern(&decl.id, Val::Unknown, target_env);
                        }
                    }
                    other => {
                        if let Some(target) = other.as_assignment_target() {
                            self.eval_assignment_target(target, Val::Unknown, child);
                        }
                    }
                }
                let _ = self.eval_stmt(&f.body, child);
                self.branch_depth -= 1;
                StmtFlow::default()
            }
            Statement::ForOfStatement(f) => {
                // Provably empty array literal `for (... of []) {}` executes 0 iterations.
                if matches!(unwrap_paren(&f.right), Expression::ArrayExpression(arr) if arr.elements.is_empty())
                {
                    return StmtFlow::default();
                }
                let guaranteed_once = matches!(
                    unwrap_paren(&f.right),
                    Expression::ArrayExpression(arr)
                        if !arr.elements.is_empty()
                            && !arr
                                .elements
                                .iter()
                                .any(|el| matches!(el, ArrayExpressionElement::SpreadElement(_)))
                );
                let child = self.new_child_env(env);
                let rhs = self.eval_expr(&f.right, child);
                let generator = if let Val::GeneratorObj(gid) = rhs {
                    Some(gid)
                } else {
                    None
                };
                if let Some(gid) = generator {
                    // The body can stop iteration before a subsequent yield segment is resumed.
                    self.step_generator_next(gid);
                } else if !matches!(
                    unwrap_paren(&f.right),
                    Expression::ArrayExpression(_) | Expression::StringLiteral(_)
                ) {
                    // A custom iterator's factory, next and return methods can all have effects.
                    self.saw_global_unresolvable = true;
                }
                // If iterating over an array/container that holds tracked objects (e.g.
                // `for (const item of [cfg]) { item.webPreferences = ...; }`), bind a single
                // element or conservatively taint multiple elements!
                let elem_val = match rhs {
                    Val::Obj(arr_id) => {
                        let obj = &self.objects[arr_id.0];
                        let nested = obj.nested_objs.clone();
                        let tainted = obj.tainted;
                        let prop_count = obj.props.len();
                        let first_prop = obj.props.get("0").cloned();
                        if tainted {
                            self.taint_obj(arr_id);
                            if nested.is_empty() {
                                Val::Unknown
                            } else {
                                Val::MaybeObjs(nested)
                            }
                        } else if nested.len() == 1 && prop_count <= 1 {
                            Val::Obj(nested[0])
                        } else if !nested.is_empty() {
                            self.taint_obj(arr_id);
                            Val::MaybeObjs(nested)
                        } else if prop_count == 1 {
                            first_prop.unwrap_or(Val::Unknown)
                        } else {
                            Val::Unknown
                        }
                    }
                    Val::MaybeObjs(ids) => {
                        for &id in &ids {
                            self.taint_obj(id);
                        }
                        Val::MaybeObjs(ids)
                    }
                    _ => Val::Unknown,
                };
                self.branch_depth += 1;
                match &f.left {
                    ForStatementLeft::VariableDeclaration(vd) => {
                        let target_env = if vd.kind == VariableDeclarationKind::Var {
                            self.var_env_of(child)
                        } else {
                            child
                        };
                        for decl in &vd.declarations {
                            self.bind_pattern(&decl.id, elem_val.clone(), target_env);
                        }
                    }
                    other => {
                        if let Some(target) = other.as_assignment_target() {
                            self.eval_assignment_target(target, elem_val, child);
                        }
                    }
                }
                let bf = self.eval_stmt(&f.body, child);
                self.branch_depth -= 1;
                if let Some(gid) = generator {
                    let empty_body = matches!(&f.body, Statement::EmptyStatement(_))
                        || matches!(&f.body, Statement::BlockStatement(block) if block.body.is_empty());
                    if empty_body {
                        self.exhaust_generator(gid);
                    } else if bf.always_abrupt && bf.continue_target.is_none() {
                        // Nested yields (including try/finally) already invalidate step_generator_next.
                        if !self.is_weak_ctx() {
                            self.generators[gid].done = true;
                        }
                    } else {
                        // We cannot prove how many more iterations run or where the iterator is
                        // suspended when user code resumes it. Do not certify this archive.
                        self.saw_global_unresolvable = true;
                    }
                }
                if guaranteed_once {
                    Self::propagate_loop_body_flow(bf)
                } else {
                    StmtFlow::default()
                }
            }
            Statement::WhileStatement(w) => {
                let test_truthy = self.static_expr_truthiness(&w.test, env);
                if test_truthy == Some(false) {
                    let _ = self.eval_expr(&w.test, env);
                    return StmtFlow::default();
                }
                let _ = self.eval_expr(&w.test, env);
                self.branch_depth += 1;
                let bf = self.eval_stmt(&w.body, env);
                self.branch_depth -= 1;
                if test_truthy == Some(true) {
                    Self::propagate_loop_body_flow(bf)
                } else {
                    StmtFlow::default()
                }
            }
            Statement::DoWhileStatement(w) => {
                self.branch_depth += 1;
                let bf = self.eval_stmt(&w.body, env);
                let _ = self.eval_expr(&w.test, env);
                self.branch_depth -= 1;
                Self::propagate_loop_body_flow(bf)
            }
            Statement::TryStatement(t) => {
                let try_may_throw = Self::stmts_may_throw(&t.block.body);
                let try_env = self.new_child_env(env);
                let try_flow = if !try_may_throw {
                    self.eval_stmts(&t.block.body, try_env)
                } else {
                    let has_uncond_throw = t
                        .block
                        .body
                        .iter()
                        .any(|s| matches!(s, Statement::ThrowStatement(_)));
                    if has_uncond_throw {
                        self.eval_stmts(&t.block.body, try_env)
                    } else {
                        self.branch_depth += 1;
                        let f = self.eval_stmts(&t.block.body, try_env);
                        self.branch_depth -= 1;
                        f
                    }
                };
                let mut catch_flow = StmtFlow::default();
                if let Some(handler) = &t.handler {
                    if try_flow.always_throws {
                        let catch_env = self.new_child_env(env);
                        if let Some(param) = &handler.param {
                            self.bind_pattern(&param.pattern, Val::Unknown, catch_env);
                        }
                        catch_flow = self.eval_stmts(&handler.body.body, catch_env);
                    } else if try_may_throw {
                        self.branch_depth += 1;
                        let catch_env = self.new_child_env(env);
                        if let Some(param) = &handler.param {
                            self.bind_pattern(&param.pattern, Val::Unknown, catch_env);
                        }
                        catch_flow = self.eval_stmts(&handler.body.body, catch_env);
                        self.branch_depth -= 1;
                    }
                }
                let fin_flow = if let Some(fin) = &t.finalizer {
                    let fin_env = self.new_child_env(env);
                    self.eval_stmts(&fin.body, fin_env)
                } else {
                    StmtFlow::default()
                };
                if fin_flow.always_abrupt {
                    fin_flow
                } else if !try_may_throw {
                    try_flow
                } else if try_flow.always_throws {
                    if t.handler.is_some() {
                        catch_flow
                    } else {
                        try_flow
                    }
                } else {
                    StmtFlow {
                        always_exits_fn: try_flow.always_exits_fn
                            && (t.handler.is_none() || catch_flow.always_exits_fn),
                        always_abrupt: try_flow.always_abrupt
                            && (t.handler.is_none() || catch_flow.always_abrupt),
                        always_throws: try_flow.always_throws
                            && (t.handler.is_none() || catch_flow.always_throws),
                        break_target: if t.handler.is_none() {
                            try_flow.break_target
                        } else if try_flow.break_target == catch_flow.break_target {
                            try_flow.break_target
                        } else {
                            None
                        },
                        continue_target: if t.handler.is_none() {
                            try_flow.continue_target
                        } else if try_flow.continue_target == catch_flow.continue_target {
                            try_flow.continue_target
                        } else {
                            None
                        },
                    }
                }
            }
            Statement::ReturnStatement(r) => {
                if let Some(arg) = &r.argument {
                    let v = self.eval_expr(arg, env);
                    self.record_return_expr(arg, v, env);
                } else {
                    let weak = self.branch_depth > 0;
                    if let Some((_, _, _, _, info)) = self.fn_ret_stack.last_mut() {
                        info.has_return = true;
                        info.ret_exprs.push((RetExpr::Nullish, weak));
                    }
                }
                StmtFlow {
                    always_exits_fn: true,
                    always_abrupt: true,
                    always_throws: false,
                    break_target: None,
                    continue_target: None,
                }
            }
            Statement::ThrowStatement(t) => {
                let _ = self.eval_expr(&t.argument, env);
                StmtFlow {
                    always_exits_fn: true,
                    always_abrupt: true,
                    always_throws: true,
                    break_target: None,
                    continue_target: None,
                }
            }
            Statement::BreakStatement(b) => StmtFlow {
                always_exits_fn: false,
                always_abrupt: true,
                always_throws: false,
                break_target: Some(b.label.as_ref().map(|l| l.name.as_str().to_owned())),
                continue_target: None,
            },
            Statement::ContinueStatement(c) => StmtFlow {
                always_exits_fn: false,
                always_abrupt: true,
                always_throws: false,
                break_target: None,
                continue_target: Some(c.label.as_ref().map(|l| l.name.as_str().to_owned())),
            },
            Statement::LabeledStatement(l) => {
                let mut f = self.eval_stmt(&l.body, env);
                if f.always_abrupt && !f.always_exits_fn && !f.always_throws {
                    if let Some(Some(ref target)) = f.break_target {
                        if target == l.label.name.as_str() {
                            f.always_abrupt = false;
                            f.break_target = None;
                        }
                    } else if let Some(Some(ref target)) = f.continue_target {
                        if target == l.label.name.as_str() {
                            f.always_abrupt = false;
                            f.continue_target = None;
                        }
                    }
                }
                f
            }
            Statement::WithStatement(w) => {
                self.saw_global_unresolvable = true;
                let _ = self.eval_expr(&w.object, env);
                self.eval_stmt(&w.body, env)
            }
            Statement::ExportDeclaration(exp) => {
                match &exp.declaration {
                    Declaration::VariableDeclaration(vd) => {
                        self.eval_var_decl(vd, env);
                        if let Some(esm_obj) = self.current_esm_exports {
                            for decl in &vd.declarations {
                                self.record_esm_pattern_exports(&decl.id, env, esm_obj);
                            }
                        }
                    }
                    Declaration::FunctionDeclaration(f) => {
                        self.eval_fn_decl(f, env);
                        if let (Some(esm_obj), Some(id)) = (self.current_esm_exports, &f.id) {
                            if let Some(slot) = self.lookup_slot(env, id.name.as_str()) {
                                let v = self.slots[slot.0].current.clone();
                                let name = id.name.as_str();
                                let origin =
                                    (self.current_file_rel.clone(), format!("slot:{}", slot.0));
                                self.record_esm_explicit_export(
                                    esm_obj,
                                    name,
                                    origin,
                                    Some(slot),
                                    v,
                                );
                            }
                        }
                    }
                    Declaration::ClassDeclaration(c) => {
                        let val = self.eval_class(c, env);
                        if let Some(id) = &c.id {
                            let slot = self.declare_binding(env, id.name.as_str());
                            self.slots[slot.0].assign(val.clone(), self.branch_depth > 0);
                            if let Some(esm_obj) = self.current_esm_exports {
                                let name = id.name.as_str();
                                let origin =
                                    (self.current_file_rel.clone(), format!("slot:{}", slot.0));
                                self.record_esm_explicit_export(
                                    esm_obj,
                                    name,
                                    origin,
                                    Some(slot),
                                    val,
                                );
                            }
                        }
                    }
                    _ => {}
                }
                StmtFlow::default()
            }
            Statement::ExportNamedDeclaration(exp) => {
                if let Some(esm_obj) = self.current_esm_exports {
                    for sp in &exp.specifiers {
                        let local_name = sp.local.name().as_str();
                        let exp_name = sp.exported.name().as_str();
                        if let Some(slot) = self.lookup_slot(env, local_name) {
                            let v = self.slots[slot.0].current.clone();
                            let origin =
                                (self.current_file_rel.clone(), format!("slot:{}", slot.0));
                            self.record_esm_explicit_export(
                                esm_obj,
                                exp_name,
                                origin,
                                Some(slot),
                                v,
                            );
                        }
                    }
                }
                StmtFlow::default()
            }
            Statement::ExportDefaultDeclaration(exp) => {
                let def_val = match &exp.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        self.eval_fn_decl(f, env);
                        if let Some(id) = &f.id {
                            self.lookup_slot(env, id.name.as_str())
                                .map(|s| self.slots[s.0].current.clone())
                                .unwrap_or(Val::Unknown)
                        } else if let Some(body) = &f.body {
                            Val::Fn(self.eval_function_body(
                                &f.params,
                                body,
                                env,
                                None,
                                f.generator,
                            ))
                        } else {
                            Val::Unknown
                        }
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        let val = self.eval_class(c, env);
                        if let Some(id) = &c.id {
                            let slot = self.declare_binding(env, id.name.as_str());
                            self.slots[slot.0].assign(val.clone(), self.branch_depth > 0);
                        }
                        val
                    }
                    other => other
                        .as_expression()
                        .map(|e| self.eval_expr(e, env))
                        .unwrap_or(Val::Unknown),
                };
                if let Some(esm_obj) = self.current_esm_exports {
                    let origin = (self.current_file_rel.clone(), "default".to_owned());
                    self.record_esm_explicit_export(esm_obj, "default", origin, None, def_val);
                }
                StmtFlow::default()
            }
            _ => StmtFlow::default(),
        }
    }

    fn record_esm_pattern_exports(&mut self, pat: &BindingPattern<'_>, env: EnvId, esm_obj: ObjId) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(slot) = self.lookup_slot(env, id.name.as_str()) {
                    let v = self.slots[slot.0].current.clone();
                    let name = id.name.as_str();
                    let origin = (self.current_file_rel.clone(), format!("slot:{}", slot.0));
                    self.record_esm_explicit_export(esm_obj, name, origin, Some(slot), v);
                }
            }
            BindingPattern::ObjectPattern(o) => {
                for p in &o.properties {
                    self.record_esm_pattern_exports(&p.value, env, esm_obj);
                }
                if let Some(r) = &o.rest {
                    self.record_esm_pattern_exports(&r.argument, env, esm_obj);
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for el in a.elements.iter().flatten() {
                    self.record_esm_pattern_exports(el, env, esm_obj);
                }
                if let Some(r) = &a.rest {
                    self.record_esm_pattern_exports(&r.argument, env, esm_obj);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                self.record_esm_pattern_exports(&ap.left, env, esm_obj);
            }
        }
    }

    fn collect_super_calls_in_stmts(
        &mut self,
        stmts: &[Statement<'_>],
        ctor_env: EnvId,
        param_names: &[Option<String>],
        reassigned_params: &HashSet<String>,
        out: &mut Vec<SuperCallArg>,
        unresolvable: &mut bool,
    ) {
        for stmt in stmts {
            match stmt {
                Statement::ExpressionStatement(es) => self.collect_super_calls_in_expr(
                    &es.expression,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                ),
                Statement::BlockStatement(b) => self.collect_super_calls_in_stmts(
                    &b.body,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                ),
                Statement::IfStatement(i) => {
                    self.collect_super_calls_in_expr(
                        &i.test,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    self.collect_super_calls_in_stmts(
                        std::slice::from_ref(&i.consequent),
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    if let Some(a) = &i.alternate {
                        self.collect_super_calls_in_stmts(
                            std::slice::from_ref(a),
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        );
                    }
                }
                Statement::ReturnStatement(r) => {
                    if let Some(arg) = &r.argument {
                        self.collect_super_calls_in_expr(
                            arg,
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        );
                    }
                }
                Statement::VariableDeclaration(vd) => {
                    for d in &vd.declarations {
                        if let Some(init) = &d.init {
                            self.collect_super_calls_in_expr(
                                init,
                                ctor_env,
                                param_names,
                                reassigned_params,
                                out,
                                unresolvable,
                            );
                        }
                    }
                }
                Statement::TryStatement(t) => {
                    self.collect_super_calls_in_stmts(
                        &t.block.body,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    if let Some(h) = &t.handler {
                        self.collect_super_calls_in_stmts(
                            &h.body.body,
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        );
                    }
                    if let Some(fin) = &t.finalizer {
                        self.collect_super_calls_in_stmts(
                            &fin.body,
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        );
                    }
                }
                Statement::SwitchStatement(sw) => {
                    self.collect_super_calls_in_expr(
                        &sw.discriminant,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    for case in &sw.cases {
                        if let Some(t) = &case.test {
                            self.collect_super_calls_in_expr(
                                t,
                                ctor_env,
                                param_names,
                                reassigned_params,
                                out,
                                unresolvable,
                            );
                        }
                        self.collect_super_calls_in_stmts(
                            &case.consequent,
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        );
                    }
                }
                Statement::ForStatement(f) => {
                    if let Some(init) = &f.init {
                        match init {
                            ForStatementInit::VariableDeclaration(vd) => {
                                for d in &vd.declarations {
                                    if let Some(e) = &d.init {
                                        self.collect_super_calls_in_expr(
                                            e,
                                            ctor_env,
                                            param_names,
                                            reassigned_params,
                                            out,
                                            unresolvable,
                                        );
                                    }
                                }
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    self.collect_super_calls_in_expr(
                                        e,
                                        ctor_env,
                                        param_names,
                                        reassigned_params,
                                        out,
                                        unresolvable,
                                    );
                                }
                            }
                        }
                    }
                    if let Some(t) = &f.test {
                        self.collect_super_calls_in_expr(
                            t,
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        );
                    }
                    if let Some(u) = &f.update {
                        self.collect_super_calls_in_expr(
                            u,
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        );
                    }
                    self.collect_super_calls_in_stmts(
                        std::slice::from_ref(&f.body),
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                Statement::ForInStatement(fi) => {
                    self.collect_super_calls_in_expr(
                        &fi.right,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    self.collect_super_calls_in_stmts(
                        std::slice::from_ref(&fi.body),
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                Statement::ForOfStatement(fo) => {
                    self.collect_super_calls_in_expr(
                        &fo.right,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    self.collect_super_calls_in_stmts(
                        std::slice::from_ref(&fo.body),
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                Statement::WhileStatement(w) => {
                    self.collect_super_calls_in_expr(
                        &w.test,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    self.collect_super_calls_in_stmts(
                        std::slice::from_ref(&w.body),
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                Statement::DoWhileStatement(dw) => {
                    self.collect_super_calls_in_stmts(
                        std::slice::from_ref(&dw.body),
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    self.collect_super_calls_in_expr(
                        &dw.test,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                Statement::ThrowStatement(t) => {
                    self.collect_super_calls_in_expr(
                        &t.argument,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                Statement::LabeledStatement(l) => {
                    self.collect_super_calls_in_stmts(
                        std::slice::from_ref(&l.body),
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                Statement::WithStatement(w) => {
                    *unresolvable = true;
                    self.collect_super_calls_in_stmts(
                        std::slice::from_ref(&w.body),
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                _ => {}
            }
        }
    }

    fn expr_refs_any_name(expr: &Expression<'_>, names: &HashSet<String>) -> bool {
        if names.is_empty() {
            return false;
        }
        match unwrap_paren(expr) {
            Expression::Identifier(id) => names.contains(id.name.as_str()),
            Expression::StaticMemberExpression(m) => Self::expr_refs_any_name(&m.object, names),
            Expression::ComputedMemberExpression(m) => {
                Self::expr_refs_any_name(&m.object, names)
                    || Self::expr_refs_any_name(&m.expression, names)
            }
            Expression::ObjectExpression(o) => o.properties.iter().any(|pk| match pk {
                ObjectPropertyKind::SpreadProperty(sp) => {
                    Self::expr_refs_any_name(&sp.argument, names)
                }
                ObjectPropertyKind::ObjectProperty(p) => {
                    Self::expr_refs_any_name(&p.value, names)
                        || p.key
                            .as_expression()
                            .is_some_and(|ke| Self::expr_refs_any_name(ke, names))
                }
            }),
            Expression::ArrayExpression(a) => a.elements.iter().any(|el| match el {
                ArrayExpressionElement::SpreadElement(sp) => {
                    Self::expr_refs_any_name(&sp.argument, names)
                }
                ArrayExpressionElement::Elision(_) => false,
                other => other
                    .as_expression()
                    .is_some_and(|e| Self::expr_refs_any_name(e, names)),
            }),
            Expression::CallExpression(c) => {
                Self::expr_refs_any_name(&c.callee, names)
                    || c.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => {
                            Self::expr_refs_any_name(&sp.argument, names)
                        }
                        other => other
                            .as_expression()
                            .is_some_and(|e| Self::expr_refs_any_name(e, names)),
                    })
            }
            Expression::ConditionalExpression(c) => {
                Self::expr_refs_any_name(&c.test, names)
                    || Self::expr_refs_any_name(&c.consequent, names)
                    || Self::expr_refs_any_name(&c.alternate, names)
            }
            Expression::LogicalExpression(l) => {
                Self::expr_refs_any_name(&l.left, names)
                    || Self::expr_refs_any_name(&l.right, names)
            }
            Expression::BinaryExpression(b) => {
                Self::expr_refs_any_name(&b.left, names)
                    || Self::expr_refs_any_name(&b.right, names)
            }
            Expression::SequenceExpression(s) => s
                .expressions
                .iter()
                .any(|e| Self::expr_refs_any_name(e, names)),
            _ => false,
        }
    }

    fn collect_super_calls_in_expr(
        &mut self,
        expr: &Expression<'_>,
        ctor_env: EnvId,
        param_names: &[Option<String>],
        reassigned_params: &HashSet<String>,
        out: &mut Vec<SuperCallArg>,
        unresolvable: &mut bool,
    ) {
        match unwrap_paren(expr) {
            Expression::CallExpression(call) => {
                if matches!(unwrap_paren(&call.callee), Expression::Super(_)) {
                    if call.arguments.is_empty() {
                        out.push(SuperCallArg::Deferred(DeferredVal::Absent));
                        return;
                    }
                    if matches!(call.arguments[0], Argument::SpreadElement(_)) {
                        out.push(SuperCallArg::Unknown);
                        *unresolvable = true;
                        return;
                    }
                    let Some(arg0) = call.arguments[0].as_expression() else {
                        out.push(SuperCallArg::Unknown);
                        return;
                    };
                    let param_set: HashSet<String> =
                        param_names.iter().flatten().cloned().collect();
                    if let Expression::Identifier(id) = unwrap_paren(arg0) {
                        if let Some(idx) = param_names
                            .iter()
                            .position(|p| p.as_deref() == Some(id.name.as_str()))
                        {
                            if !reassigned_params.contains(id.name.as_str()) {
                                out.push(SuperCallArg::Param(idx));
                                return;
                            }
                            out.push(SuperCallArg::Unknown);
                            return;
                        }
                    }
                    if !Self::expr_refs_any_name(arg0, &param_set) {
                        let snap = self.snapshot_deferred_expr(arg0, ctor_env);
                        out.push(SuperCallArg::Deferred(snap));
                        return;
                    }
                    // Handle `super({ ...opts, webPreferences: { preload: ui } })`: if an explicit
                    // `webPreferences` property follows any spreads and does not depend on ctor params,
                    // `snapshot_deferred_expr` resolves `webPreferences` unambiguously!
                    if let Expression::ObjectExpression(obj_expr) = unwrap_paren(arg0) {
                        let mut saw_wp = false;
                        let mut wp_safe = false;
                        let mut spread_after_wp = false;
                        for pk in &obj_expr.properties {
                            match pk {
                                ObjectPropertyKind::SpreadProperty(_) => {
                                    if saw_wp {
                                        spread_after_wp = true;
                                    }
                                }
                                ObjectPropertyKind::ObjectProperty(prop) => {
                                    let kn = prop
                                        .key
                                        .static_name()
                                        .and_then(|n| n.as_str().map(str::to_owned))
                                        .or_else(|| {
                                            prop.key.as_expression().and_then(static_string_expr)
                                        });
                                    if kn.as_deref() == Some("webPreferences")
                                        && prop.kind == PropertyKind::Init
                                    {
                                        saw_wp = true;
                                        wp_safe =
                                            !Self::expr_refs_any_name(&prop.value, &param_set);
                                    }
                                }
                            }
                        }
                        if saw_wp && wp_safe && !spread_after_wp {
                            let snap = self.snapshot_deferred_expr(arg0, ctor_env);
                            out.push(SuperCallArg::Deferred(snap));
                            return;
                        }
                    }
                    out.push(SuperCallArg::Unknown);
                    return;
                }
                self.collect_super_calls_in_expr(
                    &call.callee,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
                for a in &call.arguments {
                    if let Some(e) = a.as_expression() {
                        self.collect_super_calls_in_expr(
                            e,
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        );
                    }
                }
            }
            Expression::SequenceExpression(s) => {
                for e in &s.expressions {
                    self.collect_super_calls_in_expr(
                        e,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
            }
            Expression::ConditionalExpression(c) => {
                self.collect_super_calls_in_expr(
                    &c.test,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
                self.collect_super_calls_in_expr(
                    &c.consequent,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
                self.collect_super_calls_in_expr(
                    &c.alternate,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
            }
            Expression::LogicalExpression(l) => {
                self.collect_super_calls_in_expr(
                    &l.left,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
                self.collect_super_calls_in_expr(
                    &l.right,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
            }
            Expression::AssignmentExpression(a) => {
                self.collect_super_calls_in_expr(
                    &a.right,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
            }
            Expression::BinaryExpression(b) => {
                self.collect_super_calls_in_expr(
                    &b.left,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
                self.collect_super_calls_in_expr(
                    &b.right,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
            }
            Expression::UnaryExpression(u) => {
                self.collect_super_calls_in_expr(
                    &u.argument,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
            }
            Expression::ObjectExpression(o) => {
                for pk in &o.properties {
                    match pk {
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            self.collect_super_calls_in_expr(
                                &sp.argument,
                                ctor_env,
                                param_names,
                                reassigned_params,
                                out,
                                unresolvable,
                            );
                        }
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if let Some(ke) = p.key.as_expression() {
                                self.collect_super_calls_in_expr(
                                    ke,
                                    ctor_env,
                                    param_names,
                                    reassigned_params,
                                    out,
                                    unresolvable,
                                );
                            }
                            self.collect_super_calls_in_expr(
                                &p.value,
                                ctor_env,
                                param_names,
                                reassigned_params,
                                out,
                                unresolvable,
                            );
                        }
                    }
                }
            }
            Expression::ArrayExpression(a) => {
                for el in &a.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(sp) => {
                            self.collect_super_calls_in_expr(
                                &sp.argument,
                                ctor_env,
                                param_names,
                                reassigned_params,
                                out,
                                unresolvable,
                            );
                        }
                        ArrayExpressionElement::Elision(_) => {}
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.collect_super_calls_in_expr(
                                    e,
                                    ctor_env,
                                    param_names,
                                    reassigned_params,
                                    out,
                                    unresolvable,
                                );
                            }
                        }
                    }
                }
            }
            Expression::NewExpression(n) => {
                self.collect_super_calls_in_expr(
                    &n.callee,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
                for a in &n.arguments {
                    match a {
                        Argument::SpreadElement(sp) => self.collect_super_calls_in_expr(
                            &sp.argument,
                            ctor_env,
                            param_names,
                            reassigned_params,
                            out,
                            unresolvable,
                        ),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.collect_super_calls_in_expr(
                                    e,
                                    ctor_env,
                                    param_names,
                                    reassigned_params,
                                    out,
                                    unresolvable,
                                );
                            }
                        }
                    }
                }
            }
            Expression::StaticMemberExpression(m) => self.collect_super_calls_in_expr(
                &m.object,
                ctor_env,
                param_names,
                reassigned_params,
                out,
                unresolvable,
            ),
            Expression::ComputedMemberExpression(m) => {
                self.collect_super_calls_in_expr(
                    &m.object,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
                self.collect_super_calls_in_expr(
                    &m.expression,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                );
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => {
                    self.collect_super_calls_in_expr(
                        &call.callee,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    for a in &call.arguments {
                        if let Some(e) = a.as_expression() {
                            self.collect_super_calls_in_expr(
                                e,
                                ctor_env,
                                param_names,
                                reassigned_params,
                                out,
                                unresolvable,
                            );
                        }
                    }
                }
                ChainElement::StaticMemberExpression(m) => self.collect_super_calls_in_expr(
                    &m.object,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                ),
                ChainElement::ComputedMemberExpression(m) => {
                    self.collect_super_calls_in_expr(
                        &m.object,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                    self.collect_super_calls_in_expr(
                        &m.expression,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
                ChainElement::PrivateFieldExpression(m) => self.collect_super_calls_in_expr(
                    &m.object,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                ),
                ChainElement::TSNonNullExpression(t) => self.collect_super_calls_in_expr(
                    &t.expression,
                    ctor_env,
                    param_names,
                    reassigned_params,
                    out,
                    unresolvable,
                ),
            },
            Expression::TemplateLiteral(t) => {
                for e in &t.expressions {
                    self.collect_super_calls_in_expr(
                        e,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
            }
            Expression::AwaitExpression(a) => self.collect_super_calls_in_expr(
                &a.argument,
                ctor_env,
                param_names,
                reassigned_params,
                out,
                unresolvable,
            ),
            Expression::YieldExpression(y) => {
                if let Some(a) = &y.argument {
                    self.collect_super_calls_in_expr(
                        a,
                        ctor_env,
                        param_names,
                        reassigned_params,
                        out,
                        unresolvable,
                    );
                }
            }
            _ => {}
        }
    }

    fn collect_assignment_target_root_names(
        target: &AssignmentTarget<'_>,
        out: &mut HashSet<String>,
    ) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                out.insert(id.name.as_str().to_owned());
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Expression::Identifier(id) = unwrap_paren(&m.object) {
                    out.insert(id.name.as_str().to_owned());
                }
                Self::collect_reassigned_ident_names_in_expr(&m.object, out);
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                if let Expression::Identifier(id) = unwrap_paren(&m.object) {
                    out.insert(id.name.as_str().to_owned());
                }
                Self::collect_reassigned_ident_names_in_expr(&m.object, out);
                Self::collect_reassigned_ident_names_in_expr(&m.expression, out);
            }
            AssignmentTarget::PrivateFieldExpression(m) => {
                Self::collect_reassigned_ident_names_in_expr(&m.object, out);
            }
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                for p in &o.properties {
                    match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) => {
                            out.insert(id.binding.name.as_str().to_owned());
                            if let Some(init) = &id.init {
                                Self::collect_reassigned_ident_names_in_expr(init, out);
                            }
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(prop) => {
                            if let Some(e) = prop.name.as_expression() {
                                Self::collect_reassigned_ident_names_in_expr(e, out);
                            }
                            match &prop.binding {
                                AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                                    Self::collect_assignment_target_root_names(&d.binding, out);
                                    Self::collect_reassigned_ident_names_in_expr(&d.init, out);
                                }
                                other => {
                                    if let Some(t) = other.as_assignment_target() {
                                        Self::collect_assignment_target_root_names(t, out);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(r) = &o.rest {
                    Self::collect_assignment_target_root_names(&r.target, out);
                }
            }
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                for el in a.elements.iter().flatten() {
                    match el {
                        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                            Self::collect_assignment_target_root_names(&d.binding, out);
                            Self::collect_reassigned_ident_names_in_expr(&d.init, out);
                        }
                        other => {
                            if let Some(t) = other.as_assignment_target() {
                                Self::collect_assignment_target_root_names(t, out);
                            }
                        }
                    }
                }
                if let Some(r) = &a.rest {
                    Self::collect_assignment_target_root_names(&r.target, out);
                }
            }
            _ => {}
        }
    }

    fn collect_reassigned_ident_names_in_expr(expr: &Expression<'_>, out: &mut HashSet<String>) {
        match unwrap_paren(expr) {
            Expression::AssignmentExpression(a) => {
                Self::collect_assignment_target_root_names(&a.left, out);
                Self::collect_reassigned_ident_names_in_expr(&a.right, out);
            }
            Expression::UpdateExpression(u) => match &u.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                    out.insert(id.name.as_str().to_owned());
                }
                SimpleAssignmentTarget::StaticMemberExpression(m) => {
                    if let Expression::Identifier(id) = unwrap_paren(&m.object) {
                        out.insert(id.name.as_str().to_owned());
                    }
                    Self::collect_reassigned_ident_names_in_expr(&m.object, out);
                }
                SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                    if let Expression::Identifier(id) = unwrap_paren(&m.object) {
                        out.insert(id.name.as_str().to_owned());
                    }
                    Self::collect_reassigned_ident_names_in_expr(&m.object, out);
                    Self::collect_reassigned_ident_names_in_expr(&m.expression, out);
                }
                _ => {}
            },
            Expression::SequenceExpression(s) => {
                for e in &s.expressions {
                    Self::collect_reassigned_ident_names_in_expr(e, out);
                }
            }
            Expression::ConditionalExpression(c) => {
                Self::collect_reassigned_ident_names_in_expr(&c.test, out);
                Self::collect_reassigned_ident_names_in_expr(&c.consequent, out);
                Self::collect_reassigned_ident_names_in_expr(&c.alternate, out);
            }
            Expression::LogicalExpression(l) => {
                Self::collect_reassigned_ident_names_in_expr(&l.left, out);
                Self::collect_reassigned_ident_names_in_expr(&l.right, out);
            }
            Expression::BinaryExpression(b) => {
                Self::collect_reassigned_ident_names_in_expr(&b.left, out);
                Self::collect_reassigned_ident_names_in_expr(&b.right, out);
            }
            Expression::UnaryExpression(u) => {
                Self::collect_reassigned_ident_names_in_expr(&u.argument, out);
            }
            Expression::CallExpression(c) => {
                Self::collect_reassigned_ident_names_in_expr(&c.callee, out);
                for a in &c.arguments {
                    match a {
                        Argument::SpreadElement(sp) => {
                            Self::collect_reassigned_ident_names_in_expr(&sp.argument, out);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                Self::collect_reassigned_ident_names_in_expr(e, out);
                            }
                        }
                    }
                }
            }
            Expression::NewExpression(n) => {
                Self::collect_reassigned_ident_names_in_expr(&n.callee, out);
                for a in &n.arguments {
                    match a {
                        Argument::SpreadElement(sp) => {
                            Self::collect_reassigned_ident_names_in_expr(&sp.argument, out);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                Self::collect_reassigned_ident_names_in_expr(e, out);
                            }
                        }
                    }
                }
            }
            Expression::ObjectExpression(o) => {
                for pk in &o.properties {
                    match pk {
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            Self::collect_reassigned_ident_names_in_expr(&sp.argument, out);
                        }
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if let Some(ke) = p.key.as_expression() {
                                Self::collect_reassigned_ident_names_in_expr(ke, out);
                            }
                            Self::collect_reassigned_ident_names_in_expr(&p.value, out);
                        }
                    }
                }
            }
            Expression::ArrayExpression(a) => {
                for el in &a.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(sp) => {
                            Self::collect_reassigned_ident_names_in_expr(&sp.argument, out);
                        }
                        ArrayExpressionElement::Elision(_) => {}
                        other => {
                            if let Some(e) = other.as_expression() {
                                Self::collect_reassigned_ident_names_in_expr(e, out);
                            }
                        }
                    }
                }
            }
            Expression::StaticMemberExpression(m) => {
                Self::collect_reassigned_ident_names_in_expr(&m.object, out);
            }
            Expression::ComputedMemberExpression(m) => {
                Self::collect_reassigned_ident_names_in_expr(&m.object, out);
                Self::collect_reassigned_ident_names_in_expr(&m.expression, out);
            }
            Expression::TemplateLiteral(t) => {
                for e in &t.expressions {
                    Self::collect_reassigned_ident_names_in_expr(e, out);
                }
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => {
                    Self::collect_reassigned_ident_names_in_expr(&call.callee, out);
                    for a in &call.arguments {
                        if let Some(e) = a.as_expression() {
                            Self::collect_reassigned_ident_names_in_expr(e, out);
                        }
                    }
                }
                ChainElement::StaticMemberExpression(m) => {
                    Self::collect_reassigned_ident_names_in_expr(&m.object, out);
                }
                ChainElement::ComputedMemberExpression(m) => {
                    Self::collect_reassigned_ident_names_in_expr(&m.object, out);
                    Self::collect_reassigned_ident_names_in_expr(&m.expression, out);
                }
                ChainElement::PrivateFieldExpression(m) => {
                    Self::collect_reassigned_ident_names_in_expr(&m.object, out);
                }
                ChainElement::TSNonNullExpression(t) => {
                    Self::collect_reassigned_ident_names_in_expr(&t.expression, out);
                }
            },
            Expression::AwaitExpression(a) => {
                Self::collect_reassigned_ident_names_in_expr(&a.argument, out);
            }
            Expression::YieldExpression(y) => {
                if let Some(a) = &y.argument {
                    Self::collect_reassigned_ident_names_in_expr(a, out);
                }
            }
            Expression::ArrowFunctionExpression(f) => match &f.body {
                ArrowFunctionBody::FunctionBody(b) => {
                    Self::collect_reassigned_ident_names_in_stmts(&b.statements, out);
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        Self::collect_reassigned_ident_names_in_expr(e, out);
                    }
                }
            },
            Expression::FunctionExpression(f) => {
                if let Some(b) = &f.body {
                    Self::collect_reassigned_ident_names_in_stmts(&b.statements, out);
                }
            }
            _ => {}
        }
    }

    fn collect_reassigned_ident_names_in_stmts(stmts: &[Statement<'_>], out: &mut HashSet<String>) {
        for stmt in stmts {
            match stmt {
                Statement::ExpressionStatement(es) => {
                    Self::collect_reassigned_ident_names_in_expr(&es.expression, out);
                }
                Statement::BlockStatement(b) => {
                    Self::collect_reassigned_ident_names_in_stmts(&b.body, out);
                }
                Statement::IfStatement(i) => {
                    Self::collect_reassigned_ident_names_in_expr(&i.test, out);
                    Self::collect_reassigned_ident_names_in_stmts(
                        std::slice::from_ref(&i.consequent),
                        out,
                    );
                    if let Some(alt) = &i.alternate {
                        Self::collect_reassigned_ident_names_in_stmts(
                            std::slice::from_ref(alt),
                            out,
                        );
                    }
                }
                Statement::SwitchStatement(sw) => {
                    Self::collect_reassigned_ident_names_in_expr(&sw.discriminant, out);
                    for case in &sw.cases {
                        if let Some(t) = &case.test {
                            Self::collect_reassigned_ident_names_in_expr(t, out);
                        }
                        Self::collect_reassigned_ident_names_in_stmts(&case.consequent, out);
                    }
                }
                Statement::ForStatement(f) => {
                    if let Some(init) = &f.init {
                        match init {
                            ForStatementInit::VariableDeclaration(vd) => {
                                for d in &vd.declarations {
                                    if let Some(e) = &d.init {
                                        Self::collect_reassigned_ident_names_in_expr(e, out);
                                    }
                                }
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    Self::collect_reassigned_ident_names_in_expr(e, out);
                                }
                            }
                        }
                    }
                    if let Some(t) = &f.test {
                        Self::collect_reassigned_ident_names_in_expr(t, out);
                    }
                    if let Some(u) = &f.update {
                        Self::collect_reassigned_ident_names_in_expr(u, out);
                    }
                    Self::collect_reassigned_ident_names_in_stmts(
                        std::slice::from_ref(&f.body),
                        out,
                    );
                }
                Statement::ForInStatement(fi) => {
                    if let Some(t) = fi.left.as_assignment_target() {
                        Self::collect_assignment_target_root_names(t, out);
                    }
                    Self::collect_reassigned_ident_names_in_expr(&fi.right, out);
                    Self::collect_reassigned_ident_names_in_stmts(
                        std::slice::from_ref(&fi.body),
                        out,
                    );
                }
                Statement::ForOfStatement(fo) => {
                    if let Some(t) = fo.left.as_assignment_target() {
                        Self::collect_assignment_target_root_names(t, out);
                    }
                    Self::collect_reassigned_ident_names_in_expr(&fo.right, out);
                    Self::collect_reassigned_ident_names_in_stmts(
                        std::slice::from_ref(&fo.body),
                        out,
                    );
                }
                Statement::WhileStatement(w) => {
                    Self::collect_reassigned_ident_names_in_expr(&w.test, out);
                    Self::collect_reassigned_ident_names_in_stmts(
                        std::slice::from_ref(&w.body),
                        out,
                    );
                }
                Statement::DoWhileStatement(dw) => {
                    Self::collect_reassigned_ident_names_in_stmts(
                        std::slice::from_ref(&dw.body),
                        out,
                    );
                    Self::collect_reassigned_ident_names_in_expr(&dw.test, out);
                }
                Statement::TryStatement(t) => {
                    Self::collect_reassigned_ident_names_in_stmts(&t.block.body, out);
                    if let Some(h) = &t.handler {
                        Self::collect_reassigned_ident_names_in_stmts(&h.body.body, out);
                    }
                    if let Some(fin) = &t.finalizer {
                        Self::collect_reassigned_ident_names_in_stmts(&fin.body, out);
                    }
                }
                Statement::ReturnStatement(r) => {
                    if let Some(a) = &r.argument {
                        Self::collect_reassigned_ident_names_in_expr(a, out);
                    }
                }
                Statement::ThrowStatement(t) => {
                    Self::collect_reassigned_ident_names_in_expr(&t.argument, out);
                }
                Statement::VariableDeclaration(vd) => {
                    for d in &vd.declarations {
                        if let Some(e) = &d.init {
                            Self::collect_reassigned_ident_names_in_expr(e, out);
                        }
                    }
                }
                Statement::LabeledStatement(l) => {
                    Self::collect_reassigned_ident_names_in_stmts(
                        std::slice::from_ref(&l.body),
                        out,
                    );
                }
                Statement::WithStatement(w) => {
                    Self::collect_reassigned_ident_names_in_expr(&w.object, out);
                    Self::collect_reassigned_ident_names_in_stmts(
                        std::slice::from_ref(&w.body),
                        out,
                    );
                }
                Statement::FunctionDeclaration(f) => {
                    if let Some(b) = &f.body {
                        Self::collect_reassigned_ident_names_in_stmts(&b.statements, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn eval_class(&mut self, c: &Class<'_>, env: EnvId) -> Val {
        let super_val = c
            .heritage
            .as_ref()
            .map(|heritage| self.eval_expr(&heritage.expression, env));

        // 1. Evaluate all computed class element keys synchronously at class definition time
        //    (per ECMAScript ClassDefinitionEvaluation, keys run BEFORE static fields/blocks).
        for elem in &c.body.body {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    if let Some(e) = m.key.as_expression() {
                        let _ = self.eval_expr(e, env);
                    }
                }
                ClassElement::PropertyDefinition(p) => {
                    if let Some(e) = p.key.as_expression() {
                        let _ = self.eval_expr(e, env);
                    }
                }
                ClassElement::AccessorProperty(a) => {
                    if let Some(e) = a.key.as_expression() {
                        let _ = self.eval_expr(e, env);
                    }
                }
                _ => {}
            }
        }

        // 2. Evaluate static fields & static blocks synchronously; capture non-static fields,
        //    static getters, and methods lazily inside isolated `FnId`s so uninstantiated classes
        //    (`dead_field_win`, `dead_static_getter`, `dead_method`) NEVER fabricate windows or
        //    mutate outer state until actually constructed or accessed!
        let mut ctor_fn: Option<FnId> = None;
        let mut methods: HashMap<String, FnId> = HashMap::new();
        let mut instance_getters = HashMap::new();
        let mut static_methods: HashMap<String, FnId> = HashMap::new();
        let mut static_getters: HashMap<String, FnId> = HashMap::new();
        let mut static_props: HashMap<String, Val> = HashMap::new();
        let mut instance_field_fns: Vec<FnId> = Vec::new();
        let mut class_callees: Vec<FnId> = Vec::new();
        struct BwCtorCapture {
            super_calls: Vec<SuperCallArg>,
            unresolvable: bool,
            param_defaults: Vec<Option<DeferredVal>>,
            param_default_fns: Vec<(usize, FnId)>,
            param_pattern_effects: Vec<ParamPatternEffect>,
            ctor_body_fn: FnId,
        }
        let mut bw_ctor_capture: Option<BwCtorCapture> = None;

        for elem in &c.body.body {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    if m.kind == MethodDefinitionKind::Constructor && !m.r#static {
                        if let Some(body) = &m.value.body {
                            if matches!(super_val, Some(Val::BrowserWindowCtor)) {
                                let ctor_env = self.new_fn_env(env);
                                let mut param_names: Vec<Option<String>> = Vec::new();
                                let mut param_defaults: Vec<Option<DeferredVal>> = Vec::new();
                                let mut param_default_fns: Vec<(usize, FnId)> = Vec::new();
                                let mut param_pattern_effects: Vec<ParamPatternEffect> = Vec::new();
                                for (idx, p) in m.value.params.items.iter().enumerate() {
                                    if let BindingPattern::BindingIdentifier(id) = &p.pattern {
                                        param_names.push(Some(id.name.as_str().to_owned()));
                                    } else {
                                        param_names.push(None);
                                    }
                                    if let Some(init) = &p.initializer {
                                        let (def_fid, def_snap) = self
                                            .capture_isolated_expr_fn_with_deferred(init, ctor_env);
                                        param_defaults.push(Some(def_snap));
                                        param_default_fns.push((idx, def_fid));
                                    } else {
                                        param_defaults.push(None);
                                    }
                                    self.collect_param_pattern_effects(
                                        &p.pattern,
                                        ctor_env,
                                        idx,
                                        Some(Vec::new()),
                                        &mut param_pattern_effects,
                                    );
                                }
                                let mut reassigned = HashSet::new();
                                Self::collect_reassigned_ident_names_in_stmts(
                                    &body.statements,
                                    &mut reassigned,
                                );
                                let mut super_calls = Vec::new();
                                let mut unresolvable = false;
                                self.collect_super_calls_in_stmts(
                                    &body.statements,
                                    ctor_env,
                                    &param_names,
                                    &reassigned,
                                    &mut super_calls,
                                    &mut unresolvable,
                                );
                                let snap = self.take_snapshot();
                                let start_obj_count = self.objects.len();
                                let start_slot_count = self.slots.len();
                                self.fn_ret_stack.push((
                                    start_obj_count,
                                    start_slot_count,
                                    HashMap::new(),
                                    Vec::new(),
                                    FnRetInfo::default(),
                                ));
                                self.deferred_depth += 1;
                                self.eval_stmts(&body.statements, ctor_env);
                                self.deferred_depth -= 1;
                                let mut ctor_info = self
                                    .fn_ret_stack
                                    .pop()
                                    .map(|(_, _, _, _, i)| i)
                                    .unwrap_or_default();
                                ctor_info.body_effect = self.diff_and_restore_snapshot(snap);
                                ctor_info.body_evaluated = true;
                                let ctor_body_fn = FnId(self.fns.len());
                                self.fns.push(ctor_info);
                                bw_ctor_capture = Some(BwCtorCapture {
                                    super_calls,
                                    unresolvable,
                                    param_defaults,
                                    param_default_fns,
                                    param_pattern_effects,
                                    ctor_body_fn,
                                });
                            } else {
                                let fid = self.eval_function_body(
                                    &m.value.params,
                                    body,
                                    env,
                                    None,
                                    m.value.generator,
                                );
                                ctor_fn = Some(fid);
                            }
                        }
                    } else if let Some(body) = &m.value.body {
                        let fid = self.eval_function_body(
                            &m.value.params,
                            body,
                            env,
                            None,
                            m.value.generator,
                        );
                        let key_name = m
                            .key
                            .static_name()
                            .and_then(|n| n.as_str().map(str::to_owned))
                            .or_else(|| m.key.as_expression().and_then(static_string_expr));
                        if m.r#static {
                            if m.kind == MethodDefinitionKind::Method {
                                if let Some(name) = key_name {
                                    static_methods.insert(name, fid);
                                } else {
                                    self.mark_fn_escaped(fid);
                                }
                            } else if m.kind == MethodDefinitionKind::Get {
                                if let Some(name) = key_name {
                                    static_getters.insert(name, fid);
                                } else {
                                    self.mark_fn_escaped(fid);
                                }
                            } else {
                                self.mark_fn_escaped(fid);
                            }
                        } else if m.kind == MethodDefinitionKind::Method {
                            if let Some(name) = key_name {
                                instance_getters.remove(&name);
                                methods.insert(name, fid);
                            } else {
                                class_callees.push(fid);
                            }
                        } else {
                            if m.kind == MethodDefinitionKind::Get {
                                if let Some(name) = key_name {
                                    methods.remove(&name);
                                    instance_getters.insert(name, fid);
                                }
                            }
                            class_callees.push(fid);
                        }
                    }
                }
                ClassElement::PropertyDefinition(p) => {
                    if let Some(val) = &p.value {
                        if p.r#static {
                            let v = self.eval_expr(val, env);
                            if let Some(name) = p
                                .key
                                .static_name()
                                .and_then(|n| n.as_str().map(str::to_owned))
                                .or_else(|| p.key.as_expression().and_then(static_string_expr))
                            {
                                static_props.insert(name, v);
                            } else {
                                self.mark_val_fns_escaped(&v);
                            }
                        } else {
                            let field_fid = self.capture_isolated_expr_fn(val, env);
                            instance_field_fns.push(field_fid);
                        }
                    }
                }
                ClassElement::AccessorProperty(a) => {
                    if let Some(val) = &a.value {
                        if a.r#static {
                            let _ = self.eval_expr(val, env);
                        } else {
                            let field_fid = self.capture_isolated_expr_fn(val, env);
                            instance_field_fns.push(field_fid);
                        }
                    }
                }
                ClassElement::StaticBlock(sb) => {
                    let child = self.new_fn_env(env);
                    self.eval_stmts(&sb.body, child);
                }
                ClassElement::TSIndexSignature(_) => {}
            }
        }

        match super_val {
            Some(Val::BrowserWindowCtor) => {
                if let Some(cap) = bw_ctor_capture {
                    let sub_idx = self.bw_subclasses.len();
                    self.bw_subclasses.push(BrowserWindowSubclassInfo {
                        super_calls: cap.super_calls,
                        unresolvable: cap.unresolvable,
                        param_defaults: cap.param_defaults,
                        param_default_fns: cap.param_default_fns,
                        param_pattern_effects: cap.param_pattern_effects,
                        ctor_body_fn: Some(cap.ctor_body_fn),
                        instance_field_fns,
                        instance_effect: StateEffect::default(),
                        callees: class_callees,
                        static_methods,
                        static_getters,
                        static_props,
                    });
                    Val::BrowserWindowSubclass(sub_idx)
                } else if !instance_field_fns.is_empty()
                    || !class_callees.is_empty()
                    || !static_methods.is_empty()
                    || !static_getters.is_empty()
                    || !static_props.is_empty()
                {
                    let sub_idx = self.bw_subclasses.len();
                    self.bw_subclasses.push(BrowserWindowSubclassInfo {
                        super_calls: vec![SuperCallArg::Param(0)],
                        unresolvable: false,
                        param_defaults: Vec::new(),
                        param_default_fns: Vec::new(),
                        param_pattern_effects: Vec::new(),
                        ctor_body_fn: None,
                        instance_field_fns,
                        instance_effect: StateEffect::default(),
                        callees: class_callees,
                        static_methods,
                        static_getters,
                        static_props,
                    });
                    Val::BrowserWindowSubclass(sub_idx)
                } else {
                    Val::BrowserWindowCtor
                }
            }
            Some(Val::BrowserWindowSubclass(parent_idx)) => {
                let has_ctor = c.body.body.iter().any(|e| {
                    matches!(
                        e,
                        ClassElement::MethodDefinition(m)
                            if m.kind == MethodDefinitionKind::Constructor && !m.r#static
                    )
                });
                if !has_ctor
                    && instance_field_fns.is_empty()
                    && class_callees.is_empty()
                    && static_methods.is_empty()
                    && static_getters.is_empty()
                    && static_props.is_empty()
                {
                    Val::BrowserWindowSubclass(parent_idx)
                } else {
                    let sub_idx = self.bw_subclasses.len();
                    self.bw_subclasses.push(BrowserWindowSubclassInfo {
                        super_calls: Vec::new(),
                        unresolvable: true,
                        param_defaults: Vec::new(),
                        param_default_fns: Vec::new(),
                        param_pattern_effects: Vec::new(),
                        ctor_body_fn: None,
                        instance_field_fns,
                        instance_effect: StateEffect::default(),
                        callees: class_callees,
                        static_methods,
                        static_getters,
                        static_props,
                    });
                    Val::BrowserWindowSubclass(sub_idx)
                }
            }
            Some(Val::BoundBrowserWindowCtor(_)) => {
                // In JS, bound functions have no `.prototype` so `class W extends BrowserWindow.bind(...)`
                // throws TypeError at class evaluation time — fail closed instead of selecting bound arg!
                self.saw_global_unresolvable = true;
                Val::Unknown
            }
            Some(Val::LocalClass(_)) | None => {
                // A constructor, instance field or inherited layout may replace a descriptor
                // on the instance. In that case the accessor remains a possible call only.
                let opaque_layout = c.body.body.iter().any(|element| match element {
                    ClassElement::PropertyDefinition(p) => !p.r#static,
                    ClassElement::AccessorProperty(p) => !p.r#static,
                    ClassElement::MethodDefinition(m) => {
                        !m.r#static && m.key.static_name().is_none()
                    }
                    _ => false,
                });
                if c.heritage.is_some() || ctor_fn.is_some() || opaque_layout {
                    instance_getters.clear();
                }
                let cid = self.local_classes.len();
                self.local_classes.push(LocalClassInfo {
                    instance_field_fns,
                    instance_effect: StateEffect::default(),
                    ctor_fn,
                    methods,
                    instance_getters,
                    static_methods,
                    static_getters,
                    static_props,
                    callees: class_callees,
                });
                Val::LocalClass(cid)
            }
            Some(_) => Val::Unknown,
        }
    }

    fn eval_property_key(&mut self, key: &PropertyKey<'_>, env: EnvId) -> Option<String> {
        if let Some(name) = key
            .static_name()
            .and_then(|n| n.as_str().map(str::to_owned))
        {
            return Some(name);
        }
        if let Some(expr) = key.as_expression() {
            return self.eval_string_expr(expr, env);
        }
        None
    }

    fn eval_string_expr(&mut self, expr: &Expression<'_>, env: EnvId) -> Option<String> {
        let e = unwrap_paren(expr);
        if let Some(s) = static_string_expr(e) {
            return Some(s);
        }
        match self.eval_expr(e, env) {
            Val::RawString(s) => Some(s),
            _ => None,
        }
    }

    /// Returns `Some(is_posix)` when `obj` is an unmutated Node `path` / `path.win32` / `path.posix` receiver.
    fn is_path_receiver(&self, obj: &Expression<'_>, env: EnvId) -> Option<bool> {
        if self.path_module_mutated {
            return None;
        }
        match unwrap_paren(obj) {
            Expression::Identifier(id) => {
                if let Some(slot) = self.lookup_slot(env, id.name.as_str()) {
                    return match self.slots[slot.0].current {
                        Val::PathModule => Some(false),
                        Val::PathPosixModule => Some(true),
                        _ => None,
                    };
                }
                (id.name.as_str() == "path").then_some(false)
            }
            Expression::CallExpression(call) => {
                if self.is_unshadowed_global(env, unwrap_paren(&call.callee), "require") {
                    if let Some(s) = call
                        .arguments
                        .first()
                        .and_then(|a| a.as_expression())
                        .and_then(static_string_expr)
                    {
                        return match s.as_str() {
                            "path" | "node:path" | "path/win32" | "node:path/win32" => Some(false),
                            "path/posix" | "node:path/posix" => Some(true),
                            _ => None,
                        };
                    }
                }
                None
            }
            Expression::StaticMemberExpression(m) => {
                if self.is_path_receiver(&m.object, env).is_some() {
                    match m.property.name.as_str() {
                        "win32" => Some(false),
                        "posix" => Some(true),
                        _ => None,
                    }
                } else {
                    None
                }
            }
            Expression::ComputedMemberExpression(m) => {
                if self.is_path_receiver(&m.object, env).is_some() {
                    match static_string_expr(&m.expression).as_deref() {
                        Some("win32") => Some(false),
                        Some("posix") => Some(true),
                        _ => None,
                    }
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn eval_path_join_or_resolve(
        &mut self,
        method: &str,
        args: &[Argument<'_>],
        is_posix: bool,
        env: EnvId,
    ) -> Val {
        if args.is_empty() || self.path_module_mutated {
            return Val::Unknown;
        }
        let mut iter = args.iter();
        let Some(first) = iter.next() else {
            return Val::Unknown;
        };
        let Some(first_expr) = first.as_expression() else {
            return Val::Unknown;
        };
        // Both `path.join` and `path.resolve` MUST be anchored at unshadowed `__dirname`;
        // CWD-relative calls like `path.resolve('./preload.js')` or `path.join('./preload.js')`
        // depend on process CWD and MUST NOT be folded against `main_dir`!
        if !self.is_unshadowed_dirname(first_expr, env) {
            for arg in args {
                if let Some(e) = arg.as_expression() {
                    let _ = self.eval_expr(e, env);
                }
            }
            return Val::Unknown;
        }
        let mut rel_parts: Vec<String> = Vec::new();
        for arg in iter {
            let Some(e) = arg.as_expression() else {
                return Val::Unknown;
            };
            if let Some(s) = self.eval_string_expr(e, env) {
                if method == "resolve" && is_absolute_path_segment(&s) {
                    return Val::Unknown;
                }
                // `path.posix.join` / `path.posix.resolve` treats `\` as a literal filename
                // character rather than a separator — NEVER fold `\` into `/`!
                if is_posix && s.contains('\\') {
                    return Val::Unknown;
                }
                rel_parts.push(s);
            } else {
                return Val::Unknown;
            }
        }
        if rel_parts.is_empty() {
            return Val::Unknown;
        }
        let joined = rel_parts.join("/");
        normalize_archive_rel_path(&self.main_dir, &joined)
            .map(Val::KnownPath)
            .unwrap_or(Val::Unknown)
    }

    fn apply_object_assign(
        &mut self,
        target_expr: &Expression<'_>,
        sources: &[Argument<'_>],
        env: EnvId,
    ) -> Val {
        if expr_touches_prototype_chain(target_expr) {
            self.saw_global_unresolvable = true;
            for src in sources {
                if let Some(e) = src.as_expression() {
                    let _ = self.eval_expr(e, env);
                }
            }
            return Val::Unknown;
        }

        let target_is_fresh_literal =
            matches!(unwrap_paren(target_expr), Expression::ObjectExpression(_));
        let target_val = self.eval_expr(target_expr, env);

        let mut source_vals = Vec::with_capacity(sources.len());
        let mut has_spread_arg = false;
        for src in sources {
            match src {
                Argument::SpreadElement(sp) => {
                    has_spread_arg = true;
                    let _ = self.eval_expr(&sp.argument, env);
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        source_vals.push(self.eval_expr(e, env));
                    }
                }
            }
        }

        let Val::Obj(target_id) = target_val else {
            if matches!(target_val, Val::LocalParam) {
                return Val::Unknown;
            }
            if matches!(target_val, Val::PathModule | Val::PathPosixModule) {
                self.path_module_mutated = true;
                self.invalidate_local_ret_exprs_all();
                return Val::Unknown;
            }
            if matches!(target_val, Val::ElectronModule) {
                self.saw_global_unresolvable = true;
                return Val::Unknown;
            }
            self.invalidate_local_ret_exprs_all();
            self.taint_val(&target_val);
            self.taint_referenced_objs_in_expr(target_expr, env);
            if matches!(target_val, Val::MaybeObjs(_))
                || has_spread_arg
                || source_vals.iter().any(|v| match v {
                    Val::Obj(sid) => {
                        let s = &self.objects[sid.0];
                        s.tainted
                            || !matches!(s.preload, PathLattice::Absent)
                            || !matches!(s.web_prefs, Val::Absent)
                    }
                    Val::Unknown | Val::MaybeObjs(_) => true,
                    _ => false,
                })
            {
                self.saw_global_unresolvable = true;
            }
            return Val::Unknown;
        };

        if !target_is_fresh_literal {
            self.invalidate_local_ret_exprs_for_objs(&[target_id]);
        }
        if has_spread_arg {
            self.taint_obj(target_id);
            return Val::Obj(target_id);
        }

        let weak = !target_is_fresh_literal && self.is_weak_ctx();
        for src_val in source_vals {
            match src_val {
                Val::Obj(src_id) => {
                    // ECMAScript `Object.assign` copies OWN enumerable properties ONLY —
                    // NEVER walk `src.proto_parent`!
                    let src_tainted = self.objects[src_id.0].tainted;
                    let src_preload = self.resolve_obj_own_preload(src_id, false);
                    let src_ever_preload = self.resolve_obj_own_preload(src_id, true);
                    let src_wp = self.resolve_obj_own_web_prefs(src_id, false);
                    let src_ever_wp = self.resolve_obj_own_web_prefs(src_id, true);
                    let src_props = self.objects[src_id.0].props.clone();
                    let src_ever_props = self.objects[src_id.0].ever_props.clone();

                    let target = &mut self.objects[target_id.0];
                    if src_tainted {
                        target.tainted = true;
                        target.preload = PathLattice::Unknown;
                        target.ever_preload = PathLattice::Unknown;
                        target.web_prefs = Val::Unknown;
                        target.ever_web_prefs = Val::Unknown;
                    } else {
                        if !matches!(src_preload, PathLattice::Absent) {
                            if target_is_fresh_literal {
                                target.preload = src_preload;
                                target.tainted = false;
                            } else if weak {
                                target.preload = target.preload.join_strict(&src_preload);
                                target.ever_preload = target.ever_preload.join(&src_ever_preload);
                            } else {
                                target.preload = target.preload.join(&src_preload);
                                target.ever_preload = target.ever_preload.join(&src_ever_preload);
                            }
                        }
                        if !matches!(src_wp, Val::Absent) {
                            target.record_nested(&src_wp);
                            if target_is_fresh_literal {
                                target.web_prefs = src_wp;
                                target.tainted = false;
                            } else if weak {
                                target.web_prefs = target.web_prefs.join_branch(&src_wp);
                                target.ever_web_prefs =
                                    target.ever_web_prefs.join_weak(&src_ever_wp);
                            } else {
                                target.web_prefs = src_wp;
                                target.ever_web_prefs =
                                    target.ever_web_prefs.join_weak(&src_ever_wp);
                            }
                        }
                        for (k, v) in src_props {
                            target.record_nested(&v);
                            if target_is_fresh_literal {
                                target.props.insert(k, v);
                            } else if weak {
                                let merged = target
                                    .props
                                    .get(&k)
                                    .map(|old| old.join_branch(&v))
                                    .unwrap_or_else(|| Val::Absent.join_branch(&v));
                                target.props.insert(k, merged);
                            } else {
                                target.props.insert(k, v);
                            }
                        }
                        for (k, v) in src_ever_props {
                            target.record_nested(&v);
                            let merged = target
                                .ever_props
                                .get(&k)
                                .map(|old| old.join_weak(&v))
                                .unwrap_or(v);
                            target.ever_props.insert(k, merged);
                        }
                    }
                }
                Val::Absent => {}
                _ => {
                    let target = &mut self.objects[target_id.0];
                    if target_is_fresh_literal {
                        target.preload = PathLattice::Unknown;
                        target.web_prefs = Val::Unknown;
                    } else {
                        self.taint_obj(target_id);
                    }
                }
            }
        }

        if target_is_fresh_literal {
            self.objects[target_id.0].finalize_fresh();
        }
        Val::Obj(target_id)
    }

    fn apply_meta_property_mutation(
        &mut self,
        target_expr: &Expression<'_>,
        key_expr: Option<&Expression<'_>>,
        extra_args: &[Argument<'_>],
        env: EnvId,
    ) {
        let mut extra_vals = Vec::with_capacity(extra_args.len());
        for arg in extra_args {
            match arg {
                Argument::SpreadElement(sp) => extra_vals.push(self.eval_expr(&sp.argument, env)),
                other => {
                    if let Some(e) = other.as_expression() {
                        extra_vals.push(self.eval_expr(e, env));
                    }
                }
            }
        }
        if expr_touches_prototype_chain(target_expr) {
            self.saw_global_unresolvable = true;
            return;
        }
        let target_val = self.eval_expr(target_expr, env);
        if matches!(target_val, Val::LocalParam) {
            return;
        }
        let key_name = key_expr.and_then(|k| self.eval_string_expr(k, env));
        if matches!(target_val, Val::MaybeObjs(_)) {
            self.taint_val(&target_val);
            for ev in &extra_vals {
                self.taint_val(ev);
            }
            if matches!(
                key_name.as_deref(),
                Some("__proto__" | "preload" | "webPreferences") | None
            ) {
                self.saw_global_unresolvable = true;
            }
            return;
        }
        let mut extra_descendants = Vec::new();
        for ev in &extra_vals {
            self.mark_val_fns_escaped(ev);
            let mut roots = Vec::new();
            collect_val_objs(ev, &mut roots);
            for root in roots {
                self.collect_obj_descendants(root, true, &mut extra_descendants);
            }
        }
        if matches!(target_val, Val::PathModule) {
            self.path_module_mutated = true;
        }
        if let Val::Obj(id) = target_val {
            self.invalidate_local_ret_exprs_for_objs(&[id]);
            let obj = &mut self.objects[id.0];
            for ev in &extra_vals {
                obj.record_nested(ev);
            }
            for &desc_id in &extra_descendants {
                if !obj.nested_objs.contains(&desc_id) {
                    obj.nested_objs.push(desc_id);
                }
            }
        } else {
            self.invalidate_local_ret_exprs_all();
        }
        match key_name.as_deref() {
            Some("__proto__") => {
                if let Val::Obj(id) = target_val {
                    self.taint_obj(id);
                } else {
                    self.saw_global_unresolvable = true;
                }
            }
            Some("preload") => {
                if let Val::Obj(id) = target_val {
                    let obj = &mut self.objects[id.0];
                    obj.preload = PathLattice::Unknown;
                    obj.ever_preload = PathLattice::Unknown;
                } else {
                    self.taint_referenced_objs_in_expr(target_expr, env);
                    self.saw_global_unresolvable = true;
                }
            }
            Some("webPreferences") => {
                if let Val::Obj(id) = target_val {
                    let obj = &mut self.objects[id.0];
                    obj.web_prefs = Val::Unknown;
                    obj.ever_web_prefs = Val::Unknown;
                } else {
                    self.taint_referenced_objs_in_expr(target_expr, env);
                    self.saw_global_unresolvable = true;
                }
            }
            Some(other) => {
                if let Val::Obj(id) = target_val {
                    let next_val = if extra_descendants.is_empty() {
                        Val::Unknown
                    } else {
                        Val::MaybeObjs(extra_descendants)
                    };
                    let obj = &mut self.objects[id.0];
                    obj.props.insert(other.to_owned(), next_val.clone());
                    let ever = obj
                        .ever_props
                        .get(other)
                        .map(|old| old.join_weak(&next_val))
                        .unwrap_or(next_val);
                    obj.ever_props.insert(other.to_owned(), ever);
                } else {
                    self.taint_referenced_objs_in_expr(target_expr, env);
                    if !self.expr_is_unresolved_global_chain(target_expr, env) {
                        self.taint_escaped_outer_objs();
                    }
                    for ev in &extra_vals {
                        self.taint_val(ev);
                    }
                }
            }
            None => {
                if let Val::Obj(id) = target_val {
                    self.taint_obj(id);
                } else {
                    self.taint_referenced_objs_in_expr(target_expr, env);
                    self.saw_global_unresolvable = true;
                }
            }
        }
    }

    fn eval_member_write(
        &mut self,
        obj_expr: &Expression<'_>,
        prop_name: Option<String>,
        rhs_val: Val,
        env: EnvId,
    ) {
        // If mutating a local object variable inside a function body (e.g.
        // `const box = {}; box.value = holder.value; return box;`), invalidate its static
        // `local_ret_exprs` snapshot so calling the function NEVER returns a stale empty object!
        if let Expression::Identifier(id) = unwrap_paren(obj_expr) {
            if let Some(slot) = self.lookup_slot(env, id.name.as_str()) {
                if let Some((_, start_slot_count, local_map, _, _)) = self.fn_ret_stack.last_mut() {
                    if slot.0 >= *start_slot_count {
                        local_map.insert(slot, RetExpr::Dynamic);
                    }
                }
            }
        }
        if expr_touches_prototype_chain(obj_expr)
            || matches!(prop_name.as_deref(), Some("prototype" | "__proto__"))
        {
            if let Val::Obj(id) = self.eval_expr(obj_expr, env) {
                self.taint_obj(id);
            }
            self.saw_global_unresolvable = true;
            return;
        }
        let base_val = self.eval_expr(obj_expr, env);
        let obj_id = match base_val {
            Val::Obj(id) => {
                self.invalidate_local_ret_exprs_for_objs(&[id]);
                id
            }
            Val::MaybeObjs(ids) => {
                for id in ids {
                    self.taint_obj(id);
                }
                if matches!(
                    prop_name.as_deref(),
                    Some("preload" | "webPreferences") | None
                ) {
                    self.saw_global_unresolvable = true;
                }
                return;
            }
            Val::LocalParam => return,
            Val::GeneratorObj(_) => {
                // Generator instances have mutable next, return and iterator methods.
                self.saw_global_unresolvable = true;
                return;
            }
            Val::PathModule => {
                self.path_module_mutated = true;
                self.invalidate_local_ret_exprs_all();
                return;
            }
            Val::ElectronModule | Val::Native(_) => {
                self.saw_global_unresolvable = true;
                self.invalidate_local_ret_exprs_all();
                return;
            }
            Val::RequireCache => {
                self.cache_mutated = true;
                if let (Some(key), Val::Obj(new_mod)) = (prop_name.as_deref(), rhs_val) {
                    if let Some(rel) = key.strip_prefix("__archive_abs__/") {
                        let cjs_key = canonical_module_cache_key_for_format(rel, None, false);
                        if let Some(info) = self.loaded_modules.get_mut(&cjs_key) {
                            info.cjs_module_obj = Some(new_mod);
                            return;
                        }
                    }
                }
                self.saw_global_unresolvable = true;
                return;
            }
            _ => {
                self.invalidate_local_ret_exprs_all();
                self.taint_referenced_objs_in_expr(obj_expr, env);
                if !self.expr_is_unresolved_global_chain(obj_expr, env) {
                    self.taint_escaped_outer_objs();
                }
                let suspicious_dynamic_rhs = prop_name.is_none()
                    && matches!(rhs_val, Val::KnownPath(_) | Val::Obj(_) | Val::MaybeObjs(_));
                if matches!(prop_name.as_deref(), Some("preload" | "webPreferences"))
                    || suspicious_dynamic_rhs
                {
                    self.saw_global_unresolvable = true;
                }
                return;
            }
        };
        let weak = self.is_weak_ctx();
        match prop_name.as_deref() {
            Some("preload") => {
                let path_val = match rhs_val {
                    Val::KnownPath(p) => PathLattice::Known(p),
                    Val::RawString(raw) if !is_absolute_path_segment(&raw) => {
                        normalize_archive_rel_path(&self.main_dir, &raw)
                            .map(PathLattice::Known)
                            .unwrap_or(PathLattice::Unknown)
                    }
                    _ => PathLattice::Unknown,
                };
                let obj = &mut self.objects[obj_id.0];
                if weak {
                    obj.preload = obj.preload.join_strict(&path_val);
                } else {
                    obj.preload = obj.preload.join(&path_val);
                }
                obj.ever_preload = obj.ever_preload.join(&path_val);
            }
            Some("webPreferences") => {
                let obj = &mut self.objects[obj_id.0];
                obj.record_nested(&rhs_val);
                if weak {
                    obj.web_prefs = obj.web_prefs.join_branch(&rhs_val);
                    obj.ever_web_prefs = obj.ever_web_prefs.join_weak(&rhs_val);
                } else {
                    obj.web_prefs = rhs_val.clone();
                    obj.ever_web_prefs = obj.ever_web_prefs.join_weak(&rhs_val);
                }
            }
            Some(other) => {
                let obj = &mut self.objects[obj_id.0];
                obj.record_nested(&rhs_val);
                if weak {
                    let merged = obj
                        .props
                        .get(other)
                        .map(|old| old.join_branch(&rhs_val))
                        .unwrap_or_else(|| Val::Absent.join_branch(&rhs_val));
                    obj.props.insert(other.to_owned(), merged);
                } else {
                    obj.props.insert(other.to_owned(), rhs_val.clone());
                }
                let ever_merged = obj
                    .ever_props
                    .get(other)
                    .map(|old| old.join_weak(&rhs_val))
                    .unwrap_or(rhs_val);
                obj.ever_props.insert(other.to_owned(), ever_merged);
            }
            None => {
                self.taint_obj(obj_id);
            }
        }
    }

    fn eval_object_literal(&mut self, obj_expr: &ObjectExpression<'_>, env: EnvId) -> Val {
        let mut state = ObjState::empty(None);
        for prop_kind in &obj_expr.properties {
            match prop_kind {
                ObjectPropertyKind::SpreadProperty(sp) => {
                    let sv = self.eval_expr(&sp.argument, env);
                    match sv {
                        Val::Obj(src_id) => {
                            // ECMAScript object spread copies OWN enumerable properties ONLY —
                            // NEVER walk `src.proto_parent`!
                            let src_tainted = self.objects[src_id.0].tainted;
                            let src_preload = self.resolve_obj_own_preload(src_id, false);
                            let src_wp = self.resolve_obj_own_web_prefs(src_id, false);
                            let src_props = self.objects[src_id.0].props.clone();
                            if src_tainted {
                                state.preload = PathLattice::Unknown;
                                state.web_prefs = Val::Unknown;
                            } else {
                                if !matches!(src_preload, PathLattice::Absent) {
                                    state.preload = src_preload;
                                }
                                if !matches!(src_wp, Val::Absent) {
                                    state.record_nested(&src_wp);
                                    state.web_prefs = src_wp;
                                }
                                for (k, v) in src_props {
                                    state.record_nested(&v);
                                    state.props.insert(k, v);
                                }
                            }
                        }
                        Val::Absent => {}
                        Val::MaybeObjs(ids) => {
                            state.tainted = true;
                            state.preload = PathLattice::Unknown;
                            state.web_prefs = Val::Unknown;
                            for src_id in ids {
                                let mut kids = Vec::new();
                                self.collect_obj_descendants(src_id, false, &mut kids);
                                for kid in kids {
                                    state.record_nested(&Val::Obj(kid));
                                }
                            }
                        }
                        _ => {
                            state.preload = PathLattice::Unknown;
                            state.web_prefs = Val::Unknown;
                        }
                    }
                }
                ObjectPropertyKind::ObjectProperty(prop) => {
                    let key_name = self.eval_property_key(&prop.key, env);
                    if prop.kind != PropertyKind::Init {
                        let v = self.eval_expr(&prop.value, env);
                        if let Val::Fn(fid) = v {
                            self.mark_fn_escaped(fid);
                        }
                        match key_name.as_deref() {
                            Some("preload") => state.preload = PathLattice::Unknown,
                            Some("webPreferences") => state.web_prefs = Val::Unknown,
                            None => {
                                state.tainted = true;
                                state.preload = PathLattice::Unknown;
                                state.web_prefs = Val::Unknown;
                            }
                            _ => {}
                        }
                        continue;
                    }
                    let val = self.eval_expr(&prop.value, env);
                    match key_name.as_deref() {
                        Some("__proto__") => {
                            state.tainted = true;
                            state.preload = PathLattice::Unknown;
                            state.web_prefs = Val::Unknown;
                        }
                        Some("preload") => {
                            state.preload = match val {
                                Val::KnownPath(p) => PathLattice::Known(p),
                                Val::RawString(raw) if !is_absolute_path_segment(&raw) => {
                                    normalize_archive_rel_path(&self.main_dir, &raw)
                                        .map(PathLattice::Known)
                                        .unwrap_or(PathLattice::Unknown)
                                }
                                _ => PathLattice::Unknown,
                            };
                        }
                        Some("webPreferences") => {
                            state.record_nested(&val);
                            state.web_prefs = val;
                        }
                        Some(other) => {
                            state.record_nested(&val);
                            state.props.insert(other.to_owned(), val);
                        }
                        None => {
                            if let Val::Fn(fid) = val {
                                // Computed / Symbol methods (e.g. `[Symbol.iterator]()`) can fire implicitly!
                                self.mark_fn_escaped(fid);
                            }
                            state.record_nested(&val);
                            state.tainted = true;
                            state.preload = PathLattice::Unknown;
                            state.web_prefs = Val::Unknown;
                        }
                    }
                }
            }
        }
        state.finalize_fresh();
        Val::Obj(self.alloc_obj(state))
    }

    fn builtin_array_len(&self, value: &Val) -> Option<usize> {
        let Val::Obj(id) = value else { return None };
        let obj = &self.objects[id.0];
        let len = obj.array_len?;
        if obj.tainted
            || obj.props.contains_key("length")
            || obj
                .props
                .keys()
                .any(|k| k.parse::<usize>().is_ok_and(|i| i >= len))
        {
            return None;
        }
        Some(len)
    }

    fn check_destructured_iterable(&mut self, value: &Val) {
        if !matches!(value, Val::RawString(_)) && self.builtin_array_len(value).is_none() {
            // Destructuring may call next only a finite number of times and then call return,
            // even for an empty pattern. Exhausting a generator would execute a different body.
            self.saw_global_unresolvable = true;
        }
    }

    fn iteration_element(&self, value: &Val, index: usize) -> Val {
        if let Val::RawString(text) = value {
            return text
                .chars()
                .nth(index)
                .map_or(Val::Absent, |c| Val::RawString(c.to_string()));
        }
        self.eval_member_read(value.clone(), Some(&index.to_string()))
    }

    fn consume_spread(&mut self, source: &Val) {
        if let Val::GeneratorObj(gid) = source {
            self.exhaust_generator(*gid);
        } else {
            self.check_destructured_iterable(source);
        }
    }

    /// Spread arguments run in order, including on native calls that otherwise special-case
    /// their first argument. Only dispatch when the complete positional list is known.
    fn eval_spread_invocation(
        &mut self,
        arguments: &[Argument<'_>],
        target: Val,
        receiver: Option<Val>,
        construct: bool,
        env: EnvId,
    ) -> Val {
        const MAX_SPREAD_ARGUMENTS: usize = 65_536;
        let mut args = Vec::new();
        for arg in arguments {
            if let Argument::SpreadElement(sp) = arg {
                let value = self.eval_expr(&sp.argument, env);
                self.consume_spread(&value);
                if let Val::RawString(text) = &value {
                    if text.chars().count() > MAX_SPREAD_ARGUMENTS.saturating_sub(args.len()) {
                        self.saw_global_unresolvable = true;
                        return Val::Unknown;
                    }
                    args.extend(text.chars().map(|ch| Val::RawString(ch.to_string())));
                } else if let Some(len) = self.builtin_array_len(&value) {
                    if len > MAX_SPREAD_ARGUMENTS.saturating_sub(args.len()) {
                        self.saw_global_unresolvable = true;
                        return Val::Unknown;
                    }
                    args.extend((0..len).map(|i| self.iteration_element(&value, i)));
                } else {
                    self.saw_global_unresolvable = true;
                    return Val::Unknown;
                }
            } else if let Some(expr) = arg.as_expression() {
                args.push(self.eval_expr(expr, env));
            }
        }
        match target {
            Val::Fn(fid) if !construct && receiver.is_none() => {
                if self.fns[fid.0].is_generator {
                    self.invoke_param_default_effects(fid, Some(&args), false);
                    return self.alloc_generator_instance(fid);
                }
                self.invoke_fn_effects(fid, Some(&args), false);
                for arg in args {
                    self.mark_val_fns_escaped(&arg);
                    self.taint_val(&arg);
                }
                self.resolve_fn_return(fid, &mut HashSet::new())
            }
            Val::BrowserWindowCtor if construct && self.deferred_depth == 0 => {
                if let Some(opts) = args.first() {
                    let preload = self.extract_window_preload_from_val(opts, false);
                    self.record_window_preload(preload);
                }
                Val::Unknown
            }
            _ => {
                self.saw_global_unresolvable = true;
                Val::Unknown
            }
        }
    }

    fn eval_array_literal(&mut self, arr: &ArrayExpression<'_>, env: EnvId) -> Val {
        let mut state = ObjState::empty(None);
        state.array_len = Some(arr.elements.len());
        let mut idx = 0usize;
        let mut saw_spread = false;
        for elem in &arr.elements {
            match elem {
                ArrayExpressionElement::SpreadElement(sp) => {
                    saw_spread = true;
                    state.tainted = true;
                    let sv = self.eval_expr(&sp.argument, env);
                    self.consume_spread(&sv);
                    let mut objs = Vec::new();
                    collect_val_objs(&sv, &mut objs);
                    for src_id in objs {
                        state.record_nested(&Val::Obj(src_id));
                        let mut kids = Vec::new();
                        self.collect_obj_descendants(src_id, false, &mut kids);
                        for kid in kids {
                            state.record_nested(&Val::Obj(kid));
                        }
                    }
                }
                ArrayExpressionElement::Elision(_) => {
                    idx += 1;
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        let v = self.eval_expr(e, env);
                        state.record_nested(&v);
                        if !saw_spread {
                            state.props.insert(idx.to_string(), v);
                        }
                    }
                    idx += 1;
                }
            }
        }
        state.finalize_fresh();
        Val::Obj(self.alloc_obj(state))
    }

    fn eval_call(&mut self, call: &CallExpression<'_>, env: EnvId) -> Val {
        if call.arguments.iter().any(Argument::is_spread) {
            let (target, _, receiver) = self.eval_chain_inner_with_recv(&call.callee, env);
            return self.eval_spread_invocation(&call.arguments, target, receiver, false, env);
        }
        let callee = unwrap_paren(&call.callee);

        // `super(...)` inside a subclass constructor is modeled structurally by
        // `BrowserWindowSubclassInfo`; do NOT treat `super` as an unknown external call that
        // taints outer option objects like `super(U)`.
        if matches!(callee, Expression::Super(_)) {
            for arg in &call.arguments {
                if let Some(e) = arg.as_expression() {
                    let _ = self.eval_expr(e, env);
                }
            }
            return Val::Unknown;
        }

        if matches!(callee, Expression::Identifier(id) if id.name.as_str() == "eval") {
            self.saw_global_unresolvable = true;
            for arg in &call.arguments {
                if let Some(e) = arg.as_expression() {
                    let _ = self.eval_expr(e, env);
                }
            }
            return Val::Unknown;
        }

        if self.is_unshadowed_global(env, callee, "String") {
            if let Some(arg0) = call.arguments.first().and_then(|a| a.as_expression()) {
                if let Some(s) = self.eval_string_expr(arg0, env) {
                    return Val::RawString(s);
                }
            }
            return Val::Unknown;
        }

        if self.is_unshadowed_global(env, callee, "fileURLToPath")
            || matches!(
                member_prop_name(callee),
                Some((recv, Some(ref m)))
                    if m == "fileURLToPath"
                        && matches!(unwrap_paren(recv), Expression::Identifier(id) if self.lookup_slot(env, id.name.as_str()).is_none())
            )
        {
            if let Some(arg0) = call.arguments.first().and_then(|a| a.as_expression()) {
                return match self.eval_expr(arg0, env) {
                    Val::FileUrl { path, is_dir } => {
                        if is_dir {
                            Val::RawString(path)
                        } else {
                            Val::KnownPath(path)
                        }
                    }
                    other => other,
                };
            }
            return Val::Unknown;
        }

        if let Some((recv, Some(method))) = member_prop_name(callee) {
            if let Some(is_posix) = self.is_path_receiver(recv, env) {
                if matches!(method.as_str(), "join" | "resolve") {
                    return self.eval_path_join_or_resolve(
                        method.as_str(),
                        &call.arguments,
                        is_posix,
                        env,
                    );
                }
            }
            if self.is_unshadowed_global(env, recv, "Object") {
                match method.as_str() {
                    "assign" => {
                        if let Some(target_arg) =
                            call.arguments.first().and_then(|a| a.as_expression())
                        {
                            return self.apply_object_assign(target_arg, &call.arguments[1..], env);
                        }
                        self.saw_global_unresolvable = true;
                        return Val::Unknown;
                    }
                    "freeze" => {
                        if let Some(arg0) = call.arguments.first().and_then(|a| a.as_expression()) {
                            return self.eval_expr(arg0, env);
                        }
                        return Val::Unknown;
                    }
                    "create" => {
                        let proto_val = call
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .map(|e| self.eval_expr(e, env))
                            .unwrap_or(Val::Absent);
                        let has_props_arg = call.arguments.len() >= 2;
                        let mut extra_vals = Vec::new();
                        for arg in call.arguments.iter().skip(1) {
                            if let Some(e) = arg.as_expression() {
                                extra_vals.push(self.eval_expr(e, env));
                            }
                        }
                        let mut state = match proto_val {
                            Val::Obj(proto_id) => ObjState::empty(Some(proto_id)),
                            _ => {
                                let mut s = ObjState::empty(None);
                                s.tainted = true;
                                s.preload = PathLattice::Unknown;
                                s.web_prefs = Val::Unknown;
                                s
                            }
                        };
                        for ev in &extra_vals {
                            state.record_nested(ev);
                        }
                        if has_props_arg {
                            state.tainted = true;
                            state.preload = PathLattice::Unknown;
                            state.web_prefs = Val::Unknown;
                        }
                        state.finalize_fresh();
                        return Val::Obj(self.alloc_obj(state));
                    }
                    "defineProperty" => {
                        if let Some(target_arg) =
                            call.arguments.first().and_then(|a| a.as_expression())
                        {
                            let key_arg = call.arguments.get(1).and_then(|a| a.as_expression());
                            let extra = call.arguments.get(2..).unwrap_or(&[]);
                            self.apply_meta_property_mutation(target_arg, key_arg, extra, env);
                        } else {
                            self.saw_global_unresolvable = true;
                        }
                        return Val::Unknown;
                    }
                    "defineProperties" | "setPrototypeOf" => {
                        let target_val = call
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .map(|e| self.eval_expr(e, env));
                        let mut extra_vals = Vec::new();
                        for arg in call.arguments.iter().skip(1) {
                            if let Some(e) = arg.as_expression() {
                                extra_vals.push(self.eval_expr(e, env));
                            }
                        }
                        if matches!(target_val, Some(Val::PathModule | Val::PathPosixModule)) {
                            self.path_module_mutated = true;
                            self.invalidate_local_ret_exprs_all();
                        } else if let Some(Val::Obj(id)) = target_val {
                            for ev in &extra_vals {
                                self.objects[id.0].record_nested(ev);
                            }
                            self.taint_obj(id);
                        } else {
                            if let Some(ref tv) = target_val {
                                self.taint_val(tv);
                            }
                            for ev in &extra_vals {
                                self.taint_val(ev);
                            }
                            self.saw_global_unresolvable = true;
                        }
                        return Val::Unknown;
                    }
                    _ => {}
                }
            }
            if self.is_unshadowed_global(env, recv, "Reflect") {
                match method.as_str() {
                    "apply" => {
                        let target_val = call
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .map(|e| self.eval_expr(e, env))
                            .unwrap_or(Val::Unknown);
                        let this_val = call
                            .arguments
                            .get(1)
                            .and_then(|a| a.as_expression())
                            .map(|e| self.eval_expr(e, env))
                            .unwrap_or(Val::Unknown);
                        let args_list_val = call
                            .arguments
                            .get(2)
                            .and_then(|a| a.as_expression())
                            .map(|e| self.eval_expr(e, env))
                            .unwrap_or(Val::Unknown);
                        for extra in call.arguments.iter().skip(3) {
                            if let Some(e) = extra.as_expression() {
                                let _ = self.eval_expr(e, env);
                            }
                        }
                        let has_spread = call
                            .arguments
                            .iter()
                            .any(|a| matches!(a, Argument::SpreadElement(_)));
                        return self.eval_reflect_apply_vals(
                            target_val,
                            this_val,
                            args_list_val,
                            has_spread,
                        );
                    }
                    "construct" => {
                        let target_val = call
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .map(|e| self.eval_expr(e, env))
                            .unwrap_or(Val::Unknown);
                        let args_list_val = call
                            .arguments
                            .get(1)
                            .and_then(|a| a.as_expression())
                            .map(|e| self.eval_expr(e, env))
                            .unwrap_or(Val::Unknown);
                        for extra in call.arguments.iter().skip(2) {
                            if let Some(e) = extra.as_expression() {
                                let _ = self.eval_expr(e, env);
                            }
                        }
                        let has_spread = call
                            .arguments
                            .iter()
                            .any(|a| matches!(a, Argument::SpreadElement(_)));
                        return self.eval_reflect_construct_vals(
                            target_val,
                            args_list_val,
                            has_spread,
                        );
                    }
                    "set" => {
                        let has_spread = call
                            .arguments
                            .iter()
                            .any(|a| matches!(a, Argument::SpreadElement(_)));
                        if !has_spread && call.arguments.len() <= 3 {
                            if let Some(target_arg) =
                                call.arguments.first().and_then(|a| a.as_expression())
                            {
                                let key_name = call
                                    .arguments
                                    .get(1)
                                    .and_then(|a| a.as_expression())
                                    .and_then(|k| self.eval_string_expr(k, env));
                                let rhs_val = call
                                    .arguments
                                    .get(2)
                                    .and_then(|a| a.as_expression())
                                    .map(|v| self.eval_expr(v, env))
                                    .unwrap_or(Val::Nullish);
                                self.eval_member_write(target_arg, key_name, rhs_val, env);
                            } else {
                                self.saw_global_unresolvable = true;
                            }
                        } else if let Some(target_arg) =
                            call.arguments.first().and_then(|a| a.as_expression())
                        {
                            let key_arg = call.arguments.get(1).and_then(|a| a.as_expression());
                            let extra = call.arguments.get(2..).unwrap_or(&[]);
                            self.apply_meta_property_mutation(target_arg, key_arg, extra, env);
                        } else {
                            self.saw_global_unresolvable = true;
                        }
                        return Val::Unknown;
                    }
                    "defineProperty" | "deleteProperty" => {
                        if let Some(target_arg) =
                            call.arguments.first().and_then(|a| a.as_expression())
                        {
                            let key_arg = call.arguments.get(1).and_then(|a| a.as_expression());
                            let extra = call.arguments.get(2..).unwrap_or(&[]);
                            self.apply_meta_property_mutation(target_arg, key_arg, extra, env);
                        } else {
                            self.saw_global_unresolvable = true;
                        }
                        return Val::Unknown;
                    }
                    "setPrototypeOf" => {
                        let target_val = call
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .map(|e| self.eval_expr(e, env));
                        let mut extra_vals = Vec::new();
                        for arg in call.arguments.iter().skip(1) {
                            if let Some(e) = arg.as_expression() {
                                extra_vals.push(self.eval_expr(e, env));
                            }
                        }
                        if matches!(target_val, Some(Val::PathModule | Val::PathPosixModule)) {
                            self.path_module_mutated = true;
                            self.invalidate_local_ret_exprs_all();
                        } else if let Some(Val::Obj(id)) = target_val {
                            for ev in &extra_vals {
                                self.objects[id.0].record_nested(ev);
                            }
                            self.taint_obj(id);
                        } else {
                            if let Some(ref tv) = target_val {
                                self.taint_val(tv);
                            }
                            for ev in &extra_vals {
                                self.taint_val(ev);
                            }
                            self.saw_global_unresolvable = true;
                        }
                        return Val::Unknown;
                    }
                    _ => {}
                }
            }
            if matches!(unwrap_paren(recv), Expression::Identifier(id) if id.name.as_str() == "Proxy")
                && method == "revocable"
            {
                self.saw_global_unresolvable = true;
                for arg in &call.arguments {
                    if let Some(e) = arg.as_expression() {
                        let _ = self.eval_expr(e, env);
                    }
                }
                return Val::Unknown;
            }
        }

        // General call: only strictly non-escaping, read-only built-ins (`console.*`,
        // `Object.keys`, `Object.isFrozen`) avoid tainting; note `Object.values` / `Object.entries`
        // extract object references and therefore MUST taint!
        let is_safe_readonly_call = matches!(
            member_prop_name(callee),
            Some((recv, Some(ref m)))
                if (self.is_unshadowed_global(env, recv, "console")
                    && matches!(m.as_str(), "log" | "info" | "warn" | "error" | "debug"))
                    || (self.is_unshadowed_global(env, recv, "Object")
                        && matches!(m.as_str(), "keys" | "isFrozen"))
        );

        // If calling a method on a tracked receiver (including grouped optional chains like
        // `(registry?.activate)()` or getter-returned receivers like `(getReg()?.activate)?.()` or
        // computed calls like `obj[prefs.preload = ui]()`), evaluate callee ONCE via
        // `eval_chain_inner_with_recv` so ECMAScript Reference receiver (`this`) is preserved
        // through grouping parentheses AND computed property keys always run!
        let (callee_val, _, recv_val) = self.eval_chain_inner_with_recv(&call.callee, env);
        self.dispatch_general_call(call, env, callee_val, recv_val, is_safe_readonly_call)
    }

    fn extract_array_elems_from_val(
        &self,
        args_list_val: &Val,
        has_spread: bool,
    ) -> (Vec<Val>, bool) {
        if has_spread {
            return (Vec::new(), true);
        }
        if let Val::Obj(id) = args_list_val {
            if !self.objects[id.0].tainted {
                let mut extracted = Vec::new();
                for i in 0..16 {
                    if let Some(v) = self.objects[id.0].props.get(&i.to_string()) {
                        extracted.push(v.clone());
                    } else {
                        break;
                    }
                }
                return (extracted, false);
            }
        }
        (Vec::new(), true)
    }

    fn alloc_generator_instance(&mut self, fid: FnId) -> Val {
        let gid = self.generators.len();
        self.generators.push(GeneratorInstance {
            fid,
            next_count: 0,
            done: false,
        });
        Val::GeneratorObj(gid)
    }

    fn step_generator_next(&mut self, gid: usize) {
        let Some(inst) = self.generators.get(gid).cloned() else {
            return;
        };
        if inst.done {
            return;
        }
        let gen_fid = inst.fid;
        let segs = self.fns[gen_fid.0].generator_segments.clone();
        let has_nested = self.fns[gen_fid.0].generator_has_nested_yield;
        if !segs.is_empty() {
            if let Some(&sfid) = segs.get(inst.next_count) {
                if !self.is_weak_ctx() {
                    self.generators[gid].next_count += 1;
                    if self.generators[gid].next_count >= segs.len() {
                        self.generators[gid].done = true;
                    }
                }
                self.invoke_fn_effects(sfid, None, true);
            } else if !self.is_weak_ctx() {
                self.generators[gid].done = true;
            }
        } else if has_nested {
            if !self.is_weak_ctx() {
                self.generators[gid].next_count += 1;
            }
            self.saw_global_unresolvable = true;
            self.invoke_fn_effects(gen_fid, None, true);
        } else {
            if !self.is_weak_ctx() {
                self.generators[gid].next_count += 1;
                self.generators[gid].done = true;
            }
            self.invoke_fn_effects(gen_fid, None, true);
        }
    }

    fn exhaust_generator(&mut self, gid: usize) {
        let Some(inst) = self.generators.get(gid).cloned() else {
            return;
        };
        if inst.done {
            return;
        }
        let segs = self.fns[inst.fid.0].generator_segments.clone();
        if !segs.is_empty() {
            for &sfid in segs.iter().skip(inst.next_count) {
                self.invoke_fn_effects(sfid, None, true);
            }
            if !self.is_weak_ctx() {
                self.generators[gid].next_count = segs.len();
                self.generators[gid].done = true;
            }
        } else {
            self.invoke_fn_effects(inst.fid, None, true);
            if !self.is_weak_ctx() {
                self.generators[gid].done = true;
            }
        }
    }

    fn module_dir_of_receiver(&self, recv: Option<&Val>) -> Option<String> {
        match recv {
            Some(Val::Obj(oid)) => self.objects[oid.0].module_dir.clone(),
            _ => None,
        }
    }

    fn apply_fn_bind_vals(&mut self, target: Val, bind_args: &[Val], uncertain: bool) -> Val {
        match target {
            Val::Native(NativeApi::ArrayFrom) => {
                self.saw_global_unresolvable = true;
                Val::Unknown
            }
            Val::BrowserWindowCtor => {
                if uncertain {
                    return Val::BoundBrowserWindowCtor(Box::new(Val::Unknown));
                }
                match bind_args.get(1) {
                    Some(bound_arg0) => Val::BoundBrowserWindowCtor(Box::new(bound_arg0.clone())),
                    None => Val::BrowserWindowCtor,
                }
            }
            Val::BoundBrowserWindowCtor(inner) => Val::BoundBrowserWindowCtor(inner),
            Val::BrowserWindowSubclass(_) => {
                self.saw_global_unresolvable = true;
                Val::Unknown
            }
            Val::Fn(fid) => Val::Fn(fid),
            Val::FnProtoCall => {
                if uncertain || bind_args.len() > 1 {
                    self.saw_global_unresolvable = true;
                    return Val::Unknown;
                }
                match bind_args.first() {
                    Some(bound_fn) => Val::BoundFnProtoCall(Box::new(bound_fn.clone())),
                    None => Val::Unknown,
                }
            }
            Val::RequireFn(dir) => {
                if uncertain {
                    self.saw_global_unresolvable = true;
                    return Val::Unknown;
                }
                match bind_args.get(1) {
                    Some(Val::RawString(s)) => Val::BoundRequireFn(dir, Some(s.clone())),
                    Some(_) => Val::BoundRequireFn(dir, None),
                    None => Val::RequireFn(dir),
                }
            }
            Val::ModuleRequireMethod(_) => {
                if uncertain {
                    self.saw_global_unresolvable = true;
                    return Val::Unknown;
                }
                let Some(dir) = self.module_dir_of_receiver(bind_args.first()) else {
                    self.saw_global_unresolvable = true;
                    return Val::Unknown;
                };
                match bind_args.get(1) {
                    Some(Val::RawString(s)) => Val::BoundRequireFn(dir, Some(s.clone())),
                    Some(_) => Val::BoundRequireFn(dir, None),
                    None => Val::RequireFn(dir),
                }
            }
            Val::BoundRequireFn(dir, spec) => Val::BoundRequireFn(dir, spec),
            _ => Val::Unknown,
        }
    }

    fn eval_reflect_apply_vals(
        &mut self,
        target_val: Val,
        this_val: Val,
        args_list_val: Val,
        has_spread: bool,
    ) -> Val {
        let (elems, uncertain) = self.extract_array_elems_from_val(&args_list_val, has_spread);
        match target_val {
            Val::Native(NativeApi::ArrayFrom) => {
                self.saw_global_unresolvable = true;
                Val::Unknown
            }
            Val::FnProtoBind => self.apply_fn_bind_vals(this_val, &elems, uncertain),
            Val::RequireFn(dir) => {
                let spec_opt = if uncertain {
                    None
                } else {
                    match elems.first() {
                        Some(Val::RawString(s)) => Some(s.clone()),
                        _ => None,
                    }
                };
                self.eval_require_spec(&dir, spec_opt)
            }
            Val::ModuleRequireMethod(_) => {
                let Some(dir) = self.module_dir_of_receiver(Some(&this_val)) else {
                    self.saw_global_unresolvable = true;
                    return Val::Unknown;
                };
                let spec_opt = if uncertain {
                    None
                } else {
                    match elems.first() {
                        Some(Val::RawString(s)) => Some(s.clone()),
                        _ => None,
                    }
                };
                self.eval_require_spec(&dir, spec_opt)
            }
            Val::BoundRequireFn(dir, spec) => self.eval_require_spec(&dir, spec),
            Val::CreateRequireFn => {
                let arg0 = if uncertain {
                    Val::Unknown
                } else {
                    elems.first().cloned().unwrap_or(Val::Unknown)
                };
                self.eval_create_require_val(arg0)
            }
            Val::ReflectConstruct => {
                let ctor_target = elems.first().cloned().unwrap_or(Val::Unknown);
                let ctor_args = elems.get(1).cloned().unwrap_or(Val::Unknown);
                self.eval_reflect_construct_vals(ctor_target, ctor_args, uncertain)
            }
            Val::Fn(fid) => {
                if self.fns[fid.0].is_generator {
                    return self.alloc_generator_instance(fid);
                }
                self.taint_val(&this_val);
                self.mark_val_fns_escaped(&this_val);
                self.taint_val(&args_list_val);
                self.mark_val_fns_escaped(&args_list_val);
                if uncertain {
                    self.mark_fn_escaped(fid);
                } else {
                    self.invoke_fn_effects(fid, Some(&elems), false);
                }
                self.resolve_fn_return(fid, &mut HashSet::new())
            }
            _ => {
                self.taint_val(&this_val);
                self.mark_val_fns_escaped(&this_val);
                self.taint_val(&args_list_val);
                self.mark_val_fns_escaped(&args_list_val);
                Val::Unknown
            }
        }
    }

    fn eval_create_require_val(&mut self, arg0: Val) -> Val {
        let parent_dir = |p: &str| -> String {
            p.rsplit_once('/')
                .map(|(d, _)| d.to_owned())
                .unwrap_or_default()
        };
        match arg0 {
            Val::FileUrl { path, is_dir } => {
                let dir = if is_dir { path } else { parent_dir(&path) };
                Val::RequireFn(dir)
            }
            Val::KnownPath(p) => Val::RequireFn(parent_dir(&p)),
            Val::RawString(s) => {
                if let Some(rel) = s.strip_prefix("__archive_abs__/") {
                    Val::RequireFn(parent_dir(rel))
                } else if let Some(norm) = normalize_archive_rel_path(&self.main_dir, &s) {
                    Val::RequireFn(parent_dir(&norm))
                } else {
                    self.saw_global_unresolvable = true;
                    Val::Unknown
                }
            }
            _ => {
                self.saw_global_unresolvable = true;
                Val::Unknown
            }
        }
    }

    fn eval_reflect_construct_vals(
        &mut self,
        target_val: Val,
        args_list_val: Val,
        has_spread: bool,
    ) -> Val {
        let extract_arg = |this: &Self, idx: usize| -> Val {
            if has_spread {
                Val::Unknown
            } else {
                match &args_list_val {
                    Val::Obj(id) if !this.objects[id.0].tainted => this.objects[id.0]
                        .props
                        .get(&idx.to_string())
                        .cloned()
                        .unwrap_or(Val::Absent),
                    _ => Val::Unknown,
                }
            }
        };
        let first_arg = extract_arg(self, 0);
        let use_ever = self.deferred_depth > 0;
        match target_val {
            Val::BrowserWindowCtor => {
                if !matches!(first_arg, Val::Absent) {
                    let p = self.extract_window_preload_from_val(&first_arg, use_ever);
                    self.record_window_preload(p);
                }
                Val::Unknown
            }
            Val::BrowserWindowSubclass(sub_idx) => {
                let mut extracted = Vec::new();
                if !has_spread {
                    if let Val::Obj(id) = &args_list_val {
                        if !self.objects[id.0].tainted {
                            for i in 0..8 {
                                if let Some(v) = self.objects[id.0].props.get(&i.to_string()) {
                                    extracted.push(v.clone());
                                } else {
                                    break;
                                }
                            }
                        }
                    }
                }
                self.construct_browser_window_subclass(
                    sub_idx,
                    &extracted,
                    None,
                    has_spread
                        || !matches!(args_list_val, Val::Obj(id) if !self.objects[id.0].tainted),
                );
                Val::Unknown
            }
            Val::BoundBrowserWindowCtor(bound_arg) => {
                let p = self.extract_window_preload_from_val(&bound_arg, use_ever);
                self.record_window_preload(p);
                Val::Unknown
            }
            Val::LocalClass(cid) => {
                self.taint_val(&args_list_val);
                self.construct_local_class(cid, None, true)
            }
            Val::Fn(fid) => {
                self.taint_val(&args_list_val);
                self.mark_fn_escaped(fid);
                Val::Unknown
            }
            _ => {
                self.taint_val(&args_list_val);
                if !matches!(
                    self.extract_window_preload_from_val(&first_arg, use_ever),
                    PathLattice::Absent
                ) {
                    self.record_window_preload(PathLattice::Unknown);
                }
                Val::Unknown
            }
        }
    }

    fn construct_browser_window_subclass(
        &mut self,
        sub_idx: usize,
        call_args: &[Val],
        raw_ast_args: Option<(&[Argument<'_>], EnvId)>,
        args_uncertain: bool,
    ) {
        let info = self.bw_subclasses[sub_idx].clone();
        self.apply_state_effect(&info.instance_effect);
        for (idx, def_fid) in &info.param_default_fns {
            let triggered = args_uncertain
                || call_args
                    .get(*idx)
                    .is_none_or(|arg| !is_definitely_defined(arg));
            if triggered {
                self.invoke_fn_effects(*def_fid, None, false);
            }
        }
        self.apply_param_pattern_effects(
            &info.param_pattern_effects,
            Some(call_args),
            args_uncertain,
        );
        if let Some(ctor_fid) = info.ctor_body_fn {
            self.invoke_fn_effects(ctor_fid, Some(call_args), args_uncertain);
        }
        for field_fid in &info.instance_field_fns {
            self.invoke_fn_effects(*field_fid, None, false);
        }
        for fid in &info.callees {
            self.mark_fn_escaped(*fid);
        }
        if info.unresolvable || info.super_calls.is_empty() {
            self.record_window_preload(PathLattice::Unknown);
            return;
        }
        let use_ever = self.deferred_depth > 0;
        for sc in &info.super_calls {
            match sc {
                SuperCallArg::Param(idx) => {
                    let default_dv = info.param_defaults.get(*idx).and_then(|o| o.as_ref());
                    if args_uncertain {
                        self.record_window_preload(PathLattice::Unknown);
                    } else if let Some(arg_val) = call_args.get(*idx) {
                        if matches!(arg_val, Val::Absent | Val::Nullish) {
                            if let Some(dv) = default_dv {
                                if use_ever {
                                    self.record_deferred_window(dv.clone());
                                } else {
                                    let p = self.extract_deferred_window_preload_mode(dv, false);
                                    self.record_window_preload(p);
                                }
                            }
                        } else if !is_definitely_defined(arg_val) && default_dv.is_some() {
                            self.record_window_preload(PathLattice::Unknown);
                        } else if use_ever {
                            if let Some((ast_args, env)) = raw_ast_args {
                                if let Some(arg_expr) =
                                    ast_args.get(*idx).and_then(|a| a.as_expression())
                                {
                                    let snap = self.snapshot_deferred_expr(arg_expr, env);
                                    self.record_deferred_window(snap);
                                }
                            } else {
                                let p = self.extract_window_preload_from_val(arg_val, true);
                                self.record_window_preload(p);
                            }
                        } else {
                            let p = self.extract_window_preload_from_val(arg_val, false);
                            self.record_window_preload(p);
                        }
                    } else if let Some(dv) = default_dv {
                        if use_ever {
                            self.record_deferred_window(dv.clone());
                        } else {
                            let p = self.extract_deferred_window_preload_mode(dv, false);
                            self.record_window_preload(p);
                        }
                    }
                }
                SuperCallArg::Deferred(dv) => {
                    if use_ever {
                        self.record_deferred_window(dv.clone());
                    } else {
                        let p = self.extract_deferred_window_preload_mode(dv, false);
                        self.record_window_preload(p);
                    }
                }
                SuperCallArg::Unknown => {
                    self.record_window_preload(PathLattice::Unknown);
                }
            }
        }
    }

    fn construct_local_class(
        &mut self,
        cid: usize,
        call_args: Option<&[Val]>,
        saw_spread: bool,
    ) -> Val {
        let info = self.local_classes[cid].clone();
        self.apply_state_effect(&info.instance_effect);
        for field_fid in &info.instance_field_fns {
            self.invoke_fn_effects(*field_fid, None, false);
        }
        if let Some(ctor_fid) = info.ctor_fn {
            self.invoke_fn_effects(ctor_fid, call_args, saw_spread);
        }
        for fid in &info.callees {
            self.mark_fn_escaped(*fid);
        }
        let mut prototype = ObjState::empty(None);
        for (name, fid) in &info.methods {
            prototype.props.insert(name.clone(), Val::Fn(*fid));
        }
        for (name, fid) in &info.instance_getters {
            prototype.props.insert(name.clone(), Val::Getter(*fid));
        }
        prototype.finalize_fresh();
        let prototype_id = self.alloc_obj(prototype);
        Val::Obj(self.alloc_obj(ObjState::empty(Some(prototype_id))))
    }

    fn eval_call_arg_values(&mut self, call: &CallExpression<'_>, env: EnvId) -> (Vec<Val>, bool) {
        let mut values = Vec::with_capacity(call.arguments.len());
        let mut spread = false;
        for arg in &call.arguments {
            if let Argument::SpreadElement(sp) = arg {
                spread = true;
                let value = self.eval_expr(&sp.argument, env);
                self.mark_val_fns_escaped(&value);
                self.taint_val(&value);
            } else if let Some(e) = arg.as_expression() {
                values.push(self.eval_expr(e, env));
            }
        }
        (values, spread)
    }

    /// Node removes a once wrapper before invoking its listener. A removal in turn emits
    /// removeListener to the listeners that are still installed, including other once wrappers.
    fn emit_tracked_event(&mut self, eid: usize, event: &str, args: &[Val], depth: usize) {
        let listeners = self.event_emitters[eid]
            .listeners
            .get(event)
            .cloned()
            .unwrap_or_default();
        if !self.event_emitters[eid].dynamic_listeners.is_empty() || depth > 32 {
            self.saw_global_unresolvable = true;
            return;
        }
        for (fid, once) in listeners {
            if once {
                if self.is_weak_ctx() {
                    if self.event_emitters[eid]
                        .listeners
                        .get("removeListener")
                        .is_some_and(|ls| !ls.is_empty())
                    {
                        // An uncertain removal can trigger or leave a meta listener for a later event.
                        self.saw_global_unresolvable = true;
                    }
                } else if let Some(pos) = self.event_emitters[eid].listeners[event]
                    .iter()
                    .position(|entry| *entry == (fid, true))
                {
                    self.remove_event_listener(eid, event, pos, depth);
                } else {
                    // Another removal's meta event already fired this once wrapper.
                    continue;
                }
            }
            self.invoke_fn_effects(fid, Some(args), false);
        }
    }

    fn remove_event_listener(&mut self, eid: usize, event: &str, pos: usize, depth: usize) {
        let listeners = self.event_emitters[eid]
            .listeners
            .get_mut(event)
            .expect("known listener");
        let (fid, _) = listeners.remove(pos);
        let args = [Val::RawString(event.to_owned()), Val::Fn(fid)];
        self.emit_tracked_event(eid, "removeListener", &args, depth + 1);
    }

    fn dispatch_general_call(
        &mut self,
        call: &CallExpression<'_>,
        env: EnvId,
        callee_val: Val,
        recv_val: Option<Val>,
        is_safe_readonly_call: bool,
    ) -> Val {
        let callee = unwrap_paren(&call.callee);
        let called_method_name = member_prop_name(callee).and_then(|(_, m)| m);

        if callee_val == Val::Native(NativeApi::ArrayFrom) {
            let (args, spread) = self.eval_call_arg_values(call, env);
            let source = args.first();
            let mapper = args.get(1);
            let array = call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .map(unwrap_paren);
            if spread {
                self.saw_global_unresolvable = true;
            } else if let Some(Expression::ArrayExpression(literal)) = array {
                if literal
                    .elements
                    .iter()
                    .any(|el| matches!(el, ArrayExpressionElement::SpreadElement(_)))
                {
                    self.saw_global_unresolvable = true;
                } else if !literal.elements.is_empty() {
                    match mapper {
                        Some(Val::Fn(fid))
                            if literal.elements.len() == 1 && !self.fns[fid.0].is_generator =>
                        {
                            let first = self
                                .eval_member_read(source.cloned().unwrap_or_default(), Some("0"));
                            self.invoke_fn_effects(
                                *fid,
                                Some(&[first, Val::PrimitiveNonUndefined]),
                                false,
                            );
                        }
                        None | Some(Val::Nullish) => {}
                        _ => self.saw_global_unresolvable = true,
                    }
                }
            } else if let (Some(Val::GeneratorObj(gid)), None | Some(Val::Nullish)) =
                (source, mapper)
            {
                self.exhaust_generator(*gid);
            } else {
                // Iterator lookup, next(), length/index getters and mapper-driven iterator
                // closing can run arbitrary code. An incomplete iteration cannot certify a path.
                self.saw_global_unresolvable = true;
            }
            return Val::Unknown;
        }
        if matches!(recv_val, Some(Val::Native(NativeApi::ArrayFrom))) {
            self.eval_call_arg_values(call, env);
            self.saw_global_unresolvable = true;
            return Val::Unknown;
        }
        if matches!(recv_val, Some(Val::Native(NativeApi::ElectronApp)))
            && called_method_name.as_deref() == Some("whenReady")
        {
            self.eval_call_arg_values(call, env);
            return Val::Native(NativeApi::ReadyPromise);
        }
        if matches!(recv_val, Some(Val::Native(NativeApi::ReadyPromise)))
            && called_method_name.as_deref() == Some("then")
        {
            let (args, spread) = self.eval_call_arg_values(call, env);
            if spread {
                self.saw_global_unresolvable = true;
            } else if let Some(Val::Fn(fid)) = args.first() {
                if !self.fns[fid.0].is_generator {
                    self.invoke_fn_effects(*fid, Some(&[Val::Nullish]), false);
                }
            }
            return Val::Unknown;
        }

        // 0. CommonJS `require(...)` / `module.require(...)` / `const load = require; load(...)`,
        //    `require.resolve(...)`, `createRequire(...)`, and `Reflect.apply(...)`!
        if let Val::RequireFn(req_dir) = callee_val {
            let mut spec_opt: Option<String> = None;
            let mut has_spread = false;
            for (idx, arg) in call.arguments.iter().enumerate() {
                match arg {
                    Argument::SpreadElement(sp) => {
                        has_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            if idx == 0 {
                                spec_opt = self.eval_string_expr(e, env);
                            } else {
                                let _ = self.eval_expr(e, env);
                            }
                        }
                    }
                }
            }
            if has_spread {
                spec_opt = None;
            }
            return self.eval_require_spec(&req_dir, spec_opt);
        }
        if let Val::ModuleRequireMethod(_) = callee_val {
            let mut spec_opt: Option<String> = None;
            let mut has_spread = false;
            for (idx, arg) in call.arguments.iter().enumerate() {
                match arg {
                    Argument::SpreadElement(sp) => {
                        has_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            if idx == 0 {
                                spec_opt = self.eval_string_expr(e, env);
                            } else {
                                let _ = self.eval_expr(e, env);
                            }
                        }
                    }
                }
            }
            if has_spread {
                spec_opt = None;
            }
            let Some(req_dir) = self.module_dir_of_receiver(recv_val.as_ref()) else {
                self.saw_global_unresolvable = true;
                return Val::Unknown;
            };
            return self.eval_require_spec(&req_dir, spec_opt);
        }
        if matches!(callee_val, Val::ProcessGetBuiltinModule) {
            let mut mod_name: Option<String> = None;
            let mut has_spread = false;
            for (idx, arg) in call.arguments.iter().enumerate() {
                match arg {
                    Argument::SpreadElement(sp) => {
                        has_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            if idx == 0 {
                                mod_name = self.eval_string_expr(e, env);
                            } else {
                                let _ = self.eval_expr(e, env);
                            }
                        }
                    }
                }
            }
            if has_spread {
                return Val::Unknown;
            }
            return match mod_name.as_deref() {
                Some("module" | "node:module") => Val::NodeModuleModule,
                Some("path" | "node:path" | "path/win32" | "node:path/win32") => {
                    if self.path_module_mutated {
                        Val::Unknown
                    } else {
                        Val::PathModule
                    }
                }
                Some("path/posix" | "node:path/posix") => {
                    if self.path_module_mutated {
                        Val::Unknown
                    } else {
                        Val::PathPosixModule
                    }
                }
                Some("events" | "node:events") => Val::EventEmitterCtor,
                Some("electron") => Val::ElectronModule,
                _ => Val::Unknown,
            };
        }
        if let Val::BoundFnProtoCall(target_box) = callee_val {
            let mut arg_vals = Vec::with_capacity(call.arguments.len());
            let mut saw_spread = false;
            for arg in &call.arguments {
                match arg {
                    Argument::SpreadElement(sp) => {
                        saw_spread = true;
                        let v = self.eval_expr(&sp.argument, env);
                        self.taint_val(&v);
                        self.mark_val_fns_escaped(&v);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            arg_vals.push(self.eval_expr(e, env));
                        }
                    }
                }
            }
            let this_arg = arg_vals.first().cloned().unwrap_or(Val::Unknown);
            let shifted = arg_vals.get(1..).unwrap_or(&[]);
            return match *target_box {
                Val::FnProtoBind => self.apply_fn_bind_vals(this_arg, shifted, saw_spread),
                Val::ModuleRequireMethod(_) => {
                    let Some(dir) = self.module_dir_of_receiver(Some(&this_arg)) else {
                        self.saw_global_unresolvable = true;
                        return Val::Unknown;
                    };
                    let spec_opt = if saw_spread {
                        None
                    } else {
                        match shifted.first() {
                            Some(Val::RawString(s)) => Some(s.clone()),
                            _ => None,
                        }
                    };
                    self.eval_require_spec(&dir, spec_opt)
                }
                Val::RequireFn(dir) => {
                    let spec_opt = if saw_spread {
                        None
                    } else {
                        match shifted.first() {
                            Some(Val::RawString(s)) => Some(s.clone()),
                            _ => None,
                        }
                    };
                    self.eval_require_spec(&dir, spec_opt)
                }
                Val::Fn(fid) => {
                    if self.fns[fid.0].is_generator {
                        return self.alloc_generator_instance(fid);
                    }
                    self.taint_val(&this_arg);
                    self.mark_val_fns_escaped(&this_arg);
                    for v in shifted {
                        self.taint_val(v);
                        self.mark_val_fns_escaped(v);
                    }
                    self.invoke_fn_effects(fid, Some(shifted), saw_spread);
                    self.resolve_fn_return(fid, &mut HashSet::new())
                }
                _ => {
                    self.taint_val(&this_arg);
                    self.mark_val_fns_escaped(&this_arg);
                    for v in shifted {
                        self.taint_val(v);
                        self.mark_val_fns_escaped(v);
                    }
                    Val::Unknown
                }
            };
        }
        if let Val::BoundRequireFn(req_dir, bound_spec) = callee_val {
            for arg in &call.arguments {
                if let Some(e) = arg.as_expression() {
                    let _ = self.eval_expr(e, env);
                }
            }
            return self.eval_require_spec(&req_dir, bound_spec);
        }
        if matches!(callee_val, Val::CreateRequireFn) {
            let mut arg0 = Val::Unknown;
            let mut has_spread = false;
            for (idx, arg) in call.arguments.iter().enumerate() {
                match arg {
                    Argument::SpreadElement(sp) => {
                        has_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            let v = self.eval_expr(e, env);
                            if idx == 0 {
                                arg0 = v;
                            }
                        }
                    }
                }
            }
            if has_spread {
                arg0 = Val::Unknown;
            }
            return self.eval_create_require_val(arg0);
        }
        if let Val::RequireResolveFn(req_dir) = callee_val {
            let mut spec_opt: Option<String> = None;
            let mut opts_val: Option<Val> = None;
            let mut has_spread = false;
            for (idx, arg) in call.arguments.iter().enumerate() {
                match arg {
                    Argument::SpreadElement(sp) => {
                        has_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            if idx == 0 {
                                spec_opt = self.eval_string_expr(e, env);
                            } else if idx == 1 {
                                opts_val = Some(self.eval_expr(e, env));
                            } else {
                                let _ = self.eval_expr(e, env);
                            }
                        }
                    }
                }
            }
            if has_spread {
                self.saw_global_unresolvable = true;
                return Val::Unknown;
            }
            if let Some(spec) = spec_opt {
                if let Some(opts) = opts_val.filter(|v| !matches!(v, Val::Absent | Val::Nullish)) {
                    let paths_val = self.eval_member_read(opts, Some("paths"));
                    if !matches!(paths_val, Val::Absent | Val::Nullish) {
                        let mut search_dirs: Vec<String> = Vec::new();
                        let mut paths_valid = false;
                        if let Val::Obj(arr_id) = paths_val {
                            if !self.objects[arr_id.0].tainted {
                                paths_valid = true;
                                for i in 0..32 {
                                    if let Some(el) =
                                        self.objects[arr_id.0].props.get(&i.to_string())
                                    {
                                        match el {
                                            Val::KnownPath(p) => search_dirs.push(p.clone()),
                                            Val::RawString(s) => {
                                                if let Some(rel) =
                                                    s.strip_prefix("__archive_abs__/")
                                                {
                                                    search_dirs.push(rel.to_owned());
                                                } else if let Some(norm) =
                                                    normalize_archive_rel_path(&self.main_dir, s)
                                                {
                                                    search_dirs.push(norm);
                                                } else {
                                                    paths_valid = false;
                                                    break;
                                                }
                                            }
                                            _ => {
                                                paths_valid = false;
                                                break;
                                            }
                                        }
                                    } else {
                                        break;
                                    }
                                }
                            }
                        }
                        if !paths_valid {
                            self.saw_global_unresolvable = true;
                            return Val::Unknown;
                        }
                        return match self
                            .module_index
                            .resolve_specifier_with_paths(&search_dirs, &spec)
                        {
                            ResolveOutcome::Found(rel) => {
                                Val::RawString(format!("__archive_abs__/{rel}"))
                            }
                            ResolveOutcome::Omitted { .. } => {
                                self.saw_global_unresolvable = true;
                                Val::Unknown
                            }
                            _ => Val::Unknown,
                        };
                    }
                }
                if let (ResolveOutcome::Found(rel), _) =
                    self.resolve_module_outcome(&req_dir, &spec, false)
                {
                    return Val::RawString(format!("__archive_abs__/{rel}"));
                }
            }
            return Val::Unknown;
        }
        if matches!(callee_val, Val::ReflectApply) {
            let mut arg_vals = Vec::with_capacity(call.arguments.len());
            let mut has_spread = false;
            for arg in &call.arguments {
                match arg {
                    Argument::SpreadElement(sp) => {
                        has_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            arg_vals.push(self.eval_expr(e, env));
                        }
                    }
                }
            }
            let target_val = arg_vals.first().cloned().unwrap_or(Val::Unknown);
            let this_val = arg_vals.get(1).cloned().unwrap_or(Val::Unknown);
            let args_list_val = arg_vals.get(2).cloned().unwrap_or(Val::Unknown);
            return self.eval_reflect_apply_vals(target_val, this_val, args_list_val, has_spread);
        }

        // 0b. `Function.prototype.call.bind(...)`, `Function.prototype.bind.{call,apply}`,
        //     `require.{bind,call,apply}`, and `module.require.{bind,call,apply}`!
        if matches!(recv_val, Some(Val::FnProtoCall))
            && matches!(called_method_name.as_deref(), Some("bind"))
        {
            let mut arg_vals = Vec::with_capacity(call.arguments.len());
            let mut saw_spread = false;
            for arg in &call.arguments {
                match arg {
                    Argument::SpreadElement(sp) => {
                        saw_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            arg_vals.push(self.eval_expr(e, env));
                        }
                    }
                }
            }
            return self.apply_fn_bind_vals(Val::FnProtoCall, &arg_vals, saw_spread);
        }
        if matches!(recv_val, Some(Val::FnProtoBind))
            && matches!(called_method_name.as_deref(), Some("call" | "apply"))
        {
            let mut arg_vals = Vec::with_capacity(call.arguments.len());
            let mut saw_spread = false;
            for arg in &call.arguments {
                match arg {
                    Argument::SpreadElement(sp) => {
                        saw_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            arg_vals.push(self.eval_expr(e, env));
                        }
                    }
                }
            }
            let target = arg_vals.first().cloned().unwrap_or(Val::Unknown);
            return if called_method_name.as_deref() == Some("call") {
                self.apply_fn_bind_vals(target, arg_vals.get(1..).unwrap_or(&[]), saw_spread)
            } else {
                let apply_arr = arg_vals.get(1).cloned().unwrap_or(Val::Unknown);
                let (elems, uncertain) = self.extract_array_elems_from_val(&apply_arr, saw_spread);
                self.apply_fn_bind_vals(target, &elems, uncertain)
            };
        }
        if let Some(Val::ModuleRequireMethod(ref default_dir)) = recv_val {
            match called_method_name.as_deref() {
                Some("bind") => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut saw_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                saw_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    return self.apply_fn_bind_vals(
                        Val::ModuleRequireMethod(default_dir.clone()),
                        &arg_vals,
                        saw_spread,
                    );
                }
                Some("call") => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut saw_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                saw_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    let Some(dir) = self.module_dir_of_receiver(arg_vals.first()) else {
                        self.saw_global_unresolvable = true;
                        return Val::Unknown;
                    };
                    let spec_opt = if saw_spread {
                        None
                    } else {
                        match arg_vals.get(1) {
                            Some(Val::RawString(s)) => Some(s.clone()),
                            _ => None,
                        }
                    };
                    return self.eval_require_spec(&dir, spec_opt);
                }
                Some("apply") => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut saw_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                saw_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    let Some(dir) = self.module_dir_of_receiver(arg_vals.first()) else {
                        self.saw_global_unresolvable = true;
                        return Val::Unknown;
                    };
                    let apply_arr = arg_vals.get(1).cloned().unwrap_or(Val::Unknown);
                    let (elems, uncertain) =
                        self.extract_array_elems_from_val(&apply_arr, saw_spread);
                    let spec_opt = if uncertain {
                        None
                    } else {
                        match elems.first() {
                            Some(Val::RawString(s)) => Some(s.clone()),
                            _ => None,
                        }
                    };
                    return self.eval_require_spec(&dir, spec_opt);
                }
                _ => {}
            }
        }
        if let Some(Val::RequireFn(ref req_dir)) = recv_val {
            match called_method_name.as_deref() {
                Some("bind") => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut saw_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                saw_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    return self.apply_fn_bind_vals(
                        Val::RequireFn(req_dir.clone()),
                        &arg_vals,
                        saw_spread,
                    );
                }
                Some("call") => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut saw_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                saw_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    let spec_opt = if saw_spread {
                        None
                    } else {
                        match arg_vals.get(1) {
                            Some(Val::RawString(s)) => Some(s.clone()),
                            _ => None,
                        }
                    };
                    return self.eval_require_spec(req_dir, spec_opt);
                }
                Some("apply") => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut saw_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                saw_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    let apply_arr = arg_vals.get(1).cloned().unwrap_or(Val::Unknown);
                    let (elems, uncertain) =
                        self.extract_array_elems_from_val(&apply_arr, saw_spread);
                    let spec_opt = if uncertain {
                        None
                    } else {
                        match elems.first() {
                            Some(Val::RawString(s)) => Some(s.clone()),
                            _ => None,
                        }
                    };
                    return self.eval_require_spec(req_dir, spec_opt);
                }
                _ => {}
            }
        }

        // 0c. Generator `.next()` / `.return()` / `.throw()` with yield-boundary stepping!
        if let Some(Val::GeneratorObj(gid)) = recv_val {
            for arg in &call.arguments {
                if let Some(e) = arg.as_expression() {
                    let v = self.eval_expr(e, env);
                    self.taint_val(&v);
                    self.mark_val_fns_escaped(&v);
                }
            }
            match called_method_name.as_deref() {
                Some("next") => self.step_generator_next(gid),
                Some("return" | "throw") => {
                    let weak = self.is_weak_ctx();
                    if let Some(inst) = self.generators.get_mut(gid) {
                        if inst.next_count == 0 {
                            // Calling `.return()` or `.throw()` on an unstarted generator
                            // completes it immediately WITHOUT executing any body statement!
                            if !weak {
                                inst.done = true;
                            }
                        } else {
                            // Mid-yield `.return()`/`.throw()` could run a `finally` block; fail
                            // closed rather than guessing whether post-yield cleanup opens windows.
                            if !weak {
                                inst.done = true;
                            }
                            self.saw_global_unresolvable = true;
                        }
                    }
                }
                _ => {}
            }
            return Val::Unknown;
        }

        // 0d. Tracked `EventEmitter` `.on()`/`.once()`/`.off()`/`.removeAllListeners()`/`.emit()`!
        if let Some(Val::EventEmitterObj(eid)) = recv_val {
            match called_method_name.as_deref() {
                Some(
                    method @ ("on"
                    | "addListener"
                    | "once"
                    | "prependListener"
                    | "prependOnceListener"),
                ) => {
                    let is_once = matches!(method, "once" | "prependOnceListener");
                    let is_prepend = matches!(method, "prependListener" | "prependOnceListener");
                    let (args, spread) = self.eval_call_arg_values(call, env);
                    let event = args.first().cloned().unwrap_or(Val::Unknown);
                    let listener = args.get(1).cloned().unwrap_or(Val::Unknown);
                    if spread {
                        self.saw_global_unresolvable = true;
                        return Val::EventEmitterObj(eid);
                    }
                    // newListener is dispatched before inserting the new callback.
                    self.emit_tracked_event(
                        eid,
                        "newListener",
                        &[event.clone(), listener.clone()],
                        0,
                    );
                    if let Val::Fn(fid) = listener {
                        let bucket = if let Val::RawString(name) = event {
                            self.event_emitters[eid].listeners.entry(name).or_default()
                        } else {
                            &mut self.event_emitters[eid].dynamic_listeners
                        };
                        if is_prepend {
                            bucket.insert(0, (fid, is_once));
                        } else {
                            bucket.push((fid, is_once));
                        }
                    } else {
                        self.saw_global_unresolvable = true;
                    }
                    return Val::EventEmitterObj(eid);
                }
                Some("emit") => {
                    let (args, spread) = self.eval_call_arg_values(call, env);
                    if let Some(Val::RawString(name)) = args.first().filter(|_| !spread) {
                        let payload = &args[1..];
                        for value in payload {
                            self.mark_val_fns_escaped(value);
                            self.taint_val(value);
                        }
                        self.emit_tracked_event(eid, name, payload, 0);
                    } else {
                        self.saw_global_unresolvable = true;
                    }
                    return Val::PrimitiveNonUndefined;
                }
                Some("off" | "removeListener") => {
                    let (args, spread) = self.eval_call_arg_values(call, env);
                    if let [Val::RawString(name), Val::Fn(target), ..] = args.as_slice() {
                        if !spread
                            && !self.is_weak_ctx()
                            && self.event_emitters[eid].dynamic_listeners.is_empty()
                        {
                            let pos = self.event_emitters[eid]
                                .listeners
                                .get(name)
                                .and_then(|ls| ls.iter().rposition(|(fid, _)| fid == target));
                            if let Some(pos) = pos {
                                self.remove_event_listener(eid, name, pos, 0);
                            }
                            return Val::EventEmitterObj(eid);
                        }
                    }
                    self.saw_global_unresolvable = true;
                    return Val::EventEmitterObj(eid);
                }
                Some("removeAllListeners") => {
                    let (args, spread) = self.eval_call_arg_values(call, env);
                    if spread
                        || self.is_weak_ctx()
                        || !self.event_emitters[eid].dynamic_listeners.is_empty()
                    {
                        self.saw_global_unresolvable = true;
                        return Val::EventEmitterObj(eid);
                    }
                    let events = match args.first() {
                        Some(Val::RawString(name)) => vec![name.clone()],
                        None => {
                            let mut names: Vec<String> = self.event_emitters[eid]
                                .listeners
                                .keys()
                                .filter(|name| *name != "removeListener")
                                .cloned()
                                .collect();
                            // Multiple non-meta lists have insertion-order-dependent notifications.
                            if names.len() > 1
                                && self.event_emitters[eid]
                                    .listeners
                                    .get("removeListener")
                                    .is_some_and(|ls| !ls.is_empty())
                            {
                                self.saw_global_unresolvable = true;
                                return Val::EventEmitterObj(eid);
                            }
                            names.push("removeListener".to_owned());
                            names
                        }
                        _ => {
                            self.saw_global_unresolvable = true;
                            return Val::EventEmitterObj(eid);
                        }
                    };
                    for name in events {
                        while let Some(pos) = self.event_emitters[eid]
                            .listeners
                            .get(&name)
                            .and_then(|ls| ls.len().checked_sub(1))
                        {
                            self.remove_event_listener(eid, &name, pos, 0);
                        }
                    }
                    return Val::EventEmitterObj(eid);
                }
                _ => {}
            }
        }

        // 1. Aliased `Reflect.construct(...)` OR `Reflect.construct.call/apply/bind(...)`!
        if matches!(callee_val, Val::ReflectConstruct) {
            let mut arg_vals = Vec::with_capacity(call.arguments.len());
            let mut has_spread = false;
            for arg in &call.arguments {
                match arg {
                    Argument::SpreadElement(sp) => {
                        has_spread = true;
                        let _ = self.eval_expr(&sp.argument, env);
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            arg_vals.push(self.eval_expr(e, env));
                        }
                    }
                }
            }
            let target_val = arg_vals.first().cloned().unwrap_or(Val::Unknown);
            let args_list_val = arg_vals.get(1).cloned().unwrap_or(Val::Unknown);
            return self.eval_reflect_construct_vals(target_val, args_list_val, has_spread);
        }
        if matches!(recv_val, Some(Val::ReflectConstruct)) {
            match called_method_name.as_deref() {
                Some("call") => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut has_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                has_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    let target_val = arg_vals.get(1).cloned().unwrap_or(Val::Unknown);
                    let args_list_val = arg_vals.get(2).cloned().unwrap_or(Val::Unknown);
                    return self.eval_reflect_construct_vals(target_val, args_list_val, has_spread);
                }
                Some("apply") => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut has_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                has_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    let apply_arr = arg_vals.get(1).cloned().unwrap_or(Val::Unknown);
                    let (target_val, args_list_val) = if !has_spread {
                        match &apply_arr {
                            Val::Obj(id) if !self.objects[id.0].tainted => (
                                self.objects[id.0]
                                    .props
                                    .get("0")
                                    .cloned()
                                    .unwrap_or(Val::Unknown),
                                self.objects[id.0]
                                    .props
                                    .get("1")
                                    .cloned()
                                    .unwrap_or(Val::Unknown),
                            ),
                            _ => (Val::Unknown, Val::Unknown),
                        }
                    } else {
                        (Val::Unknown, Val::Unknown)
                    };
                    return self.eval_reflect_construct_vals(target_val, args_list_val, has_spread);
                }
                Some("bind") => {
                    for arg in &call.arguments {
                        if let Some(e) = arg.as_expression() {
                            let _ = self.eval_expr(e, env);
                        }
                    }
                    self.saw_global_unresolvable = true;
                    return Val::Unknown;
                }
                _ => {}
            }
        }

        // 2. `.bind` / `.call` / `.apply` on `BrowserWindow` or tracked local functions!
        if called_method_name.as_deref() == Some("bind") {
            match recv_val {
                Some(Val::BrowserWindowCtor) => {
                    let mut arg_vals = Vec::with_capacity(call.arguments.len());
                    let mut saw_spread = false;
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                saw_spread = true;
                                let _ = self.eval_expr(&sp.argument, env);
                            }
                            other => {
                                if let Some(e) = other.as_expression() {
                                    arg_vals.push(self.eval_expr(e, env));
                                }
                            }
                        }
                    }
                    if saw_spread {
                        return Val::BoundBrowserWindowCtor(Box::new(Val::Unknown));
                    }
                    return match arg_vals.get(1) {
                        Some(bound_arg0) => {
                            Val::BoundBrowserWindowCtor(Box::new(bound_arg0.clone()))
                        }
                        None => Val::BrowserWindowCtor,
                    };
                }
                Some(Val::BoundBrowserWindowCtor(inner)) => {
                    for arg in &call.arguments {
                        if let Some(e) = arg.as_expression() {
                            let _ = self.eval_expr(e, env);
                        }
                    }
                    return Val::BoundBrowserWindowCtor(inner);
                }
                Some(Val::Fn(fid)) => {
                    for arg in &call.arguments {
                        if let Some(e) = arg.as_expression() {
                            let v = self.eval_expr(e, env);
                            self.mark_val_fns_escaped(&v);
                        }
                    }
                    return Val::Fn(fid);
                }
                _ => {}
            }
        }
        if let Some(Val::Fn(fid)) = recv_val {
            if matches!(called_method_name.as_deref(), Some("call" | "apply")) {
                let mut arg_vals = Vec::with_capacity(call.arguments.len());
                let mut saw_spread = false;
                for arg in &call.arguments {
                    match arg {
                        Argument::SpreadElement(sp) => {
                            saw_spread = true;
                            let v = self.eval_expr(&sp.argument, env);
                            self.taint_val(&v);
                            self.mark_val_fns_escaped(&v);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                let v = self.eval_expr(e, env);
                                self.taint_val(&v);
                                self.mark_val_fns_escaped(&v);
                                arg_vals.push(v);
                            }
                        }
                    }
                }
                if self.fns[fid.0].is_generator {
                    if called_method_name.as_deref() == Some("call") && !saw_spread {
                        let shifted = arg_vals.get(1..).unwrap_or(&[]);
                        self.invoke_param_default_effects(fid, Some(shifted), false);
                    } else {
                        self.invoke_param_default_effects(fid, None, true);
                    }
                    return self.alloc_generator_instance(fid);
                }
                if called_method_name.as_deref() == Some("call") && !saw_spread {
                    let shifted = arg_vals.get(1..).unwrap_or(&[]);
                    self.invoke_fn_effects(fid, Some(shifted), false);
                } else {
                    self.mark_fn_escaped(fid);
                }
                return self.resolve_fn_return(fid, &mut HashSet::new());
            }
        }

        if !is_safe_readonly_call {
            if let Some(rv) = &recv_val {
                if !matches!(callee_val, Val::Fn(_)) {
                    self.mark_val_fns_escaped(rv);
                }
                self.taint_val(rv);
                if matches!(rv, Val::Unknown)
                    && !self.expr_is_unresolved_global_chain(&call.callee, env)
                {
                    self.taint_escaped_outer_objs();
                }
            }
        }

        let mut arg_vals = Vec::with_capacity(call.arguments.len());
        let mut spread_vals = Vec::new();
        let mut saw_spread = false;
        let is_known_local_fn = matches!(callee_val, Val::Fn(_));
        for arg in &call.arguments {
            match arg {
                Argument::SpreadElement(sp) => {
                    saw_spread = true;
                    let v = self.eval_expr(&sp.argument, env);
                    if !is_safe_readonly_call {
                        self.mark_val_fns_escaped(&v);
                        if !is_known_local_fn {
                            self.taint_val(&v);
                        }
                    }
                    spread_vals.push(v);
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        let v = self.eval_expr(e, env);
                        if !is_safe_readonly_call {
                            self.mark_val_fns_escaped(&v);
                            if !is_known_local_fn {
                                self.taint_val(&v);
                            }
                        }
                        arg_vals.push(v);
                    }
                }
            }
        }
        match callee_val {
            Val::Fn(fn_id) => {
                if self.fns[fn_id.0].is_generator {
                    // Per ECMAScript §27.5.3.4, calling a generator function evaluates parameter
                    // default initializers SYNCHRONOUSLY before suspending at `suspendedStart`,
                    // while its body does NOT execute until `.next()` (or iteration/escape)!
                    self.invoke_param_default_effects(fn_id, Some(&arg_vals), saw_spread);
                    return self.alloc_generator_instance(fn_id);
                }
                // Check & invoke parameter defaults BEFORE tainting call arguments so destructured
                // object defaults like `function init({ x = new BrowserWindow(U) }) {}; init({ x: 0 })`
                // can inspect the untainted passed object literal!
                self.invoke_fn_effects(fn_id, Some(&arg_vals), saw_spread);
                if !is_safe_readonly_call {
                    for v in &arg_vals {
                        self.taint_val(v);
                    }
                    for v in &spread_vals {
                        self.taint_val(v);
                    }
                }
                self.resolve_fn_return(fn_id, &mut HashSet::new())
            }
            _ => Val::Unknown,
        }
    }

    /// Evaluate the body of a `CallExpression` inside an optional chain AFTER `call.callee` has
    /// already been evaluated once by `eval_chain_inner_with_recv`, preventing double evaluation
    /// of side-effecting computed keys / callees.
    fn eval_chain_call_body(
        &mut self,
        call: &CallExpression<'_>,
        env: EnvId,
        callee_val: Val,
        recv_val: Option<Val>,
    ) -> Val {
        if call.arguments.iter().any(Argument::is_spread) {
            return self.eval_spread_invocation(&call.arguments, callee_val, recv_val, false, env);
        }
        let callee = unwrap_paren(&call.callee);
        let is_pure_builtin_callee = matches!(
            callee,
            Expression::Identifier(id) if id.name.as_str() == "eval"
        ) || self.is_unshadowed_global(env, callee, "String")
            || self.is_unshadowed_global(env, callee, "fileURLToPath")
            || matches!(
                member_prop_name(callee),
                Some((recv, Some(ref method)))
                    if (self.is_path_receiver(recv, env).is_some()
                        && matches!(method.as_str(), "join" | "resolve"))
                        || (method == "fileURLToPath"
                            && matches!(unwrap_paren(recv), Expression::Identifier(id) if self.lookup_slot(env, id.name.as_str()).is_none()))
                        || (self.is_unshadowed_global(env, recv, "Object")
                            && matches!(
                                method.as_str(),
                                "assign"
                                    | "freeze"
                                    | "create"
                                    | "defineProperty"
                                    | "defineProperties"
                                    | "setPrototypeOf"
                            ))
                        || (self.is_unshadowed_global(env, recv, "Reflect")
                            && matches!(
                                method.as_str(),
                                "apply"
                                    | "construct"
                                    | "set"
                                    | "defineProperty"
                                    | "deleteProperty"
                                    | "setPrototypeOf"
                            ))
                        || (matches!(unwrap_paren(recv), Expression::Identifier(id) if id.name.as_str() == "Proxy")
                            && method == "revocable")
            );
        if is_pure_builtin_callee {
            return self.eval_call(call, env);
        }
        let is_safe_readonly_call = matches!(
            member_prop_name(callee),
            Some((recv, Some(ref m)))
                if (self.is_unshadowed_global(env, recv, "console")
                    && matches!(m.as_str(), "log" | "info" | "warn" | "error" | "debug"))
                    || (self.is_unshadowed_global(env, recv, "Object")
                        && matches!(m.as_str(), "keys" | "isFrozen"))
        );
        self.dispatch_general_call(call, env, callee_val, recv_val, is_safe_readonly_call)
    }

    fn eval_new(&mut self, n: &NewExpression<'_>, env: EnvId) -> Val {
        if n.arguments.iter().any(Argument::is_spread) {
            let target = self.eval_expr(&n.callee, env);
            return self.eval_spread_invocation(&n.arguments, target, None, true, env);
        }
        let callee = unwrap_paren(&n.callee);

        if matches!(callee, Expression::Identifier(id) if matches!(id.name.as_str(), "Proxy" | "Function"))
        {
            self.saw_global_unresolvable = true;
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    let _ = self.eval_expr(e, env);
                }
            }
            return Val::Unknown;
        }

        if self.is_unshadowed_global(env, callee, "URL") {
            if n.arguments.len() == 2 {
                if let (Some(a0), Some(a1)) = (
                    n.arguments[0].as_expression(),
                    n.arguments[1].as_expression(),
                ) {
                    let rel_opt = self.eval_string_expr(a0, env);
                    let base_val = self.eval_expr(a1, env);
                    if let Some(rel) = rel_opt {
                        let base_dir = match base_val {
                            Val::FileUrl { path, is_dir } => Some(if is_dir {
                                path
                            } else {
                                path.rsplit_once('/')
                                    .map(|(d, _)| d.to_owned())
                                    .unwrap_or_default()
                            }),
                            _ if expr_is_import_meta_url(a1) => Some(self.main_dir.clone()),
                            _ => None,
                        };
                        if let Some(bdir) = base_dir {
                            if let Some((path, is_dir)) =
                                resolve_relative_url_to_archive_path(&bdir, &rel)
                            {
                                return Val::FileUrl { path, is_dir };
                            }
                        }
                    }
                }
            }
            return Val::Unknown;
        }

        let callee_val = self.eval_expr(&n.callee, env);
        match callee_val {
            Val::EventEmitterCtor => {
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        let _ = self.eval_expr(e, env);
                    }
                }
                let eid = self.event_emitters.len();
                self.event_emitters.push(EventEmitterState::default());
                Val::EventEmitterObj(eid)
            }
            Val::BrowserWindowCtor => {
                if n.arguments.is_empty() {
                    return Val::Unknown;
                }
                let Some(arg0) = n.arguments[0].as_expression() else {
                    self.record_window_preload(PathLattice::Unknown);
                    return Val::Unknown;
                };
                if self.deferred_depth > 0 {
                    let snap = self.snapshot_deferred_expr(arg0, env);
                    self.record_deferred_window(snap);
                } else {
                    let opts_val = self.eval_expr(arg0, env);
                    let preload = self.extract_window_preload_from_val(&opts_val, false);
                    self.record_window_preload(preload);
                }
                for extra in n.arguments.iter().skip(1) {
                    if let Some(e) = extra.as_expression() {
                        let _ = self.eval_expr(e, env);
                    }
                }
                Val::Unknown
            }
            Val::BrowserWindowSubclass(sub_idx) => {
                let mut call_args = Vec::with_capacity(n.arguments.len());
                let mut saw_spread = false;
                for arg in &n.arguments {
                    match arg {
                        Argument::SpreadElement(sp) => {
                            saw_spread = true;
                            let _ = self.eval_expr(&sp.argument, env);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                call_args.push(self.eval_expr(e, env));
                            }
                        }
                    }
                }
                self.construct_browser_window_subclass(
                    sub_idx,
                    &call_args,
                    Some((&n.arguments, env)),
                    saw_spread,
                );
                Val::Unknown
            }
            Val::BoundBrowserWindowCtor(bound_arg) => {
                let preload =
                    self.extract_window_preload_from_val(&bound_arg, self.deferred_depth > 0);
                self.record_window_preload(preload);
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        let _ = self.eval_expr(e, env);
                    }
                }
                Val::Unknown
            }
            Val::LocalClass(cid) => {
                let mut call_args = Vec::with_capacity(n.arguments.len());
                let mut spread_vals = Vec::new();
                let mut saw_spread = false;
                for arg in &n.arguments {
                    match arg {
                        Argument::SpreadElement(sp) => {
                            saw_spread = true;
                            let v = self.eval_expr(&sp.argument, env);
                            self.mark_val_fns_escaped(&v);
                            spread_vals.push(v);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                let v = self.eval_expr(e, env);
                                self.mark_val_fns_escaped(&v);
                                call_args.push(v);
                            }
                        }
                    }
                }
                let inst = self.construct_local_class(cid, Some(&call_args), saw_spread);
                for v in &call_args {
                    self.taint_val(v);
                }
                for v in &spread_vals {
                    self.taint_val(v);
                }
                inst
            }
            Val::Fn(fid) => {
                let mut call_args = Vec::with_capacity(n.arguments.len());
                let mut spread_vals = Vec::new();
                let mut saw_spread = false;
                for arg in &n.arguments {
                    match arg {
                        Argument::SpreadElement(sp) => {
                            saw_spread = true;
                            let v = self.eval_expr(&sp.argument, env);
                            self.mark_val_fns_escaped(&v);
                            spread_vals.push(v);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                let v = self.eval_expr(e, env);
                                self.mark_val_fns_escaped(&v);
                                call_args.push(v);
                            }
                        }
                    }
                }
                self.invoke_fn_effects(fid, Some(&call_args), saw_spread);
                for v in &call_args {
                    self.taint_val(v);
                }
                for v in &spread_vals {
                    self.taint_val(v);
                }
                Val::Unknown
            }
            _ => {
                let mut arg0_val = None;
                let mut arg0_spread = false;
                for (idx, arg) in n.arguments.iter().enumerate() {
                    match arg {
                        Argument::SpreadElement(sp) => {
                            if idx == 0 {
                                arg0_spread = true;
                            }
                            let v = self.eval_expr(&sp.argument, env);
                            self.taint_val(&v);
                            self.mark_val_fns_escaped(&v);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                let v = self.eval_expr(e, env);
                                if idx == 0 {
                                    arg0_val = Some(v.clone());
                                }
                                self.taint_val(&v);
                                self.mark_val_fns_escaped(&v);
                            }
                        }
                    }
                }
                if arg0_spread {
                    self.record_window_preload(PathLattice::Unknown);
                } else if let Some(v0) = arg0_val {
                    if !matches!(
                        self.extract_window_preload_from_val(&v0, self.deferred_depth > 0),
                        PathLattice::Absent
                    ) {
                        self.record_window_preload(PathLattice::Unknown);
                    }
                }
                Val::Unknown
            }
        }
    }

    /// Evaluate a member/call step inside ONE ECMAScript `ChainExpression` while faithfully
    /// modeling optional short-circuit boundaries:
    /// - NEVER unwraps `ParenthesizedExpression` or recurses into a nested closed `ChainExpression`!
    ///   In ECMAScript, parentheses terminate an optional chain: `(absent?.foo)[prefs.preload = ui]`
    ///   and `(absent?.foo)[prefs.preload = ui]?.bar` DO execute `prefs.preload = ui` before
    ///   throwing, whereas unparenthesized `absent?.foo[prefs.preload = ui]` short-circuits.
    /// - If an optional base inside the SAME chain is proven `Val::Nullish`, subsequent computed
    ///   subscripts and call arguments in that chain are NOT evaluated (`absent?.[prefs.preload = ui]`).
    /// - If an optional base is uncertain (`Val::Unknown` / `Val::MaybeObjs`), subsequent subscripts
    ///   and call arguments execute inside `branch_depth += 1` (weak context).
    fn eval_chain_inner_with_recv(
        &mut self,
        expr: &Expression<'_>,
        env: EnvId,
    ) -> (Val, bool, Option<Val>) {
        match expr {
            Expression::StaticMemberExpression(m) => {
                let (base, base_sc, _) = self.eval_chain_inner_with_recv(&m.object, env);
                if (m.optional || base_sc) && is_nullish(&base) {
                    return (Val::Nullish, true, Some(Val::Nullish));
                }
                let sc = base_sc || (m.optional && !is_definitely_non_nullish(&base));
                let prop = m.property.name.as_str();
                let mut val = self.eval_member_read_mut(base.clone(), Some(prop));
                if sc {
                    val = val.join_branch(&Val::Nullish);
                }
                (val, sc, Some(base))
            }
            Expression::ComputedMemberExpression(m) => {
                let (base, base_sc, _) = self.eval_chain_inner_with_recv(&m.object, env);
                if (m.optional || base_sc) && is_nullish(&base) {
                    return (Val::Nullish, true, Some(Val::Nullish));
                }
                let sc = base_sc || (m.optional && !is_definitely_non_nullish(&base));
                let prop = if sc {
                    self.branch_depth += 1;
                    let p = self.eval_string_expr(&m.expression, env);
                    self.branch_depth -= 1;
                    p
                } else {
                    self.eval_string_expr(&m.expression, env)
                };
                let mut val = self.eval_member_read_mut(base.clone(), prop.as_deref());
                if sc {
                    val = val.join_branch(&Val::Nullish);
                }
                (val, sc, Some(base))
            }
            Expression::PrivateFieldExpression(m) => {
                let (base, base_sc, _) = self.eval_chain_inner_with_recv(&m.object, env);
                if (m.optional || base_sc) && is_nullish(&base) {
                    return (Val::Nullish, true, Some(Val::Nullish));
                }
                let sc = base_sc || (m.optional && !is_definitely_non_nullish(&base));
                let mut val = self.eval_member_read(base.clone(), None);
                if sc {
                    val = val.join_branch(&Val::Nullish);
                }
                (val, sc, Some(base))
            }
            Expression::CallExpression(call) => {
                let (v, sc) = self.eval_chain_call(call, env);
                (v, sc, None)
            }
            Expression::TSNonNullExpression(t) => {
                self.eval_chain_inner_with_recv(&t.expression, env)
            }
            // Grouping parentheses, closed ChainExpressions, and TS casts TERMINATE optional
            // short-circuit propagation (`base_sc = false`), while PRESERVING the ECMAScript
            // Reference receiver (`this`, e.g. `(registry?.activate)?.()` keeps `this = registry`)!
            Expression::ParenthesizedExpression(p) => {
                let (val, _, recv) = self.eval_chain_inner_with_recv(&p.expression, env);
                (val, false, recv)
            }
            Expression::ChainExpression(c) => {
                let (val, _, recv) = self.eval_chain_element_with_recv(&c.expression, env);
                (val, false, recv)
            }
            Expression::TSAsExpression(t) => {
                let (val, _, recv) = self.eval_chain_inner_with_recv(&t.expression, env);
                (val, false, recv)
            }
            Expression::TSSatisfiesExpression(t) => {
                let (val, _, recv) = self.eval_chain_inner_with_recv(&t.expression, env);
                (val, false, recv)
            }
            Expression::TSTypeAssertion(t) => {
                let (val, _, recv) = self.eval_chain_inner_with_recv(&t.expression, env);
                (val, false, recv)
            }
            other => (self.eval_expr(other, env), false, None),
        }
    }

    fn eval_chain_inner(&mut self, expr: &Expression<'_>, env: EnvId) -> (Val, bool) {
        let (v, sc, _) = self.eval_chain_inner_with_recv(expr, env);
        (v, sc)
    }

    fn eval_chain_call(&mut self, call: &CallExpression<'_>, env: EnvId) -> (Val, bool) {
        let (callee_val, callee_sc, recv_val) = self.eval_chain_inner_with_recv(&call.callee, env);
        if (call.optional || callee_sc) && is_nullish(&callee_val) {
            return (Val::Nullish, true);
        }
        let sc = callee_sc || (call.optional && !is_definitely_non_nullish(&callee_val));
        if sc {
            self.branch_depth += 1;
            let mut v = self.eval_chain_call_body(call, env, callee_val, recv_val);
            self.branch_depth -= 1;
            v = v.join_branch(&Val::Nullish);
            (v, true)
        } else {
            (
                self.eval_chain_call_body(call, env, callee_val, recv_val),
                false,
            )
        }
    }

    fn eval_chain_element_with_recv(
        &mut self,
        elem: &ChainElement<'_>,
        env: EnvId,
    ) -> (Val, bool, Option<Val>) {
        match elem {
            ChainElement::StaticMemberExpression(m) => {
                let (base, base_sc, _) = self.eval_chain_inner_with_recv(&m.object, env);
                if (m.optional || base_sc) && is_nullish(&base) {
                    return (Val::Nullish, true, Some(Val::Nullish));
                }
                let sc = base_sc || (m.optional && !is_definitely_non_nullish(&base));
                let prop = m.property.name.as_str();
                let mut val = self.eval_member_read(base.clone(), Some(prop));
                if sc {
                    val = val.join_branch(&Val::Nullish);
                }
                (val, sc, Some(base))
            }
            ChainElement::ComputedMemberExpression(m) => {
                let (base, base_sc, _) = self.eval_chain_inner_with_recv(&m.object, env);
                if (m.optional || base_sc) && is_nullish(&base) {
                    return (Val::Nullish, true, Some(Val::Nullish));
                }
                let sc = base_sc || (m.optional && !is_definitely_non_nullish(&base));
                let prop = if sc {
                    self.branch_depth += 1;
                    let p = self.eval_string_expr(&m.expression, env);
                    self.branch_depth -= 1;
                    p
                } else {
                    self.eval_string_expr(&m.expression, env)
                };
                let mut val = self.eval_member_read(base.clone(), prop.as_deref());
                if sc {
                    val = val.join_branch(&Val::Nullish);
                }
                (val, sc, Some(base))
            }
            ChainElement::PrivateFieldExpression(m) => {
                let (base, base_sc, _) = self.eval_chain_inner_with_recv(&m.object, env);
                if (m.optional || base_sc) && is_nullish(&base) {
                    return (Val::Nullish, true, Some(Val::Nullish));
                }
                let sc = base_sc || (m.optional && !is_definitely_non_nullish(&base));
                let mut val = self.eval_member_read(base.clone(), None);
                if sc {
                    val = val.join_branch(&Val::Nullish);
                }
                (val, sc, Some(base))
            }
            ChainElement::CallExpression(call) => {
                let (v, sc) = self.eval_chain_call(call, env);
                (v, sc, None)
            }
            ChainElement::TSNonNullExpression(t) => {
                self.eval_chain_inner_with_recv(&t.expression, env)
            }
        }
    }

    fn eval_chain_element(&mut self, elem: &ChainElement<'_>, env: EnvId) -> (Val, bool) {
        let (v, sc, _) = self.eval_chain_element_with_recv(elem, env);
        (v, sc)
    }

    fn eval_delete_target(
        &mut self,
        obj_expr: &Expression<'_>,
        prop_expr: Option<&Expression<'_>>,
        static_prop: Option<String>,
        optional: bool,
        in_chain: bool,
        env: EnvId,
    ) {
        if expr_touches_prototype_chain(obj_expr) {
            self.saw_global_unresolvable = true;
            return;
        }
        let (target_val, base_sc) = if in_chain {
            self.eval_chain_inner(obj_expr, env)
        } else {
            (self.eval_expr(obj_expr, env), false)
        };
        if (optional || (in_chain && base_sc)) && is_nullish(&target_val) {
            // Optional chain short-circuits cleanly: neither property expression nor delete runs!
            return;
        }
        let sc = (in_chain && base_sc) || (optional && !is_definitely_non_nullish(&target_val));
        let prop_name = match (static_prop, prop_expr) {
            (Some(s), _) => Some(s),
            (None, Some(pe)) => {
                if sc {
                    self.branch_depth += 1;
                    let p = self.eval_string_expr(pe, env);
                    self.branch_depth -= 1;
                    p
                } else {
                    self.eval_string_expr(pe, env)
                }
            }
            (None, None) => None,
        };
        match target_val {
            Val::Obj(obj_id) => {
                self.invalidate_local_ret_exprs_for_objs(&[obj_id]);
                match prop_name.as_deref() {
                    Some("preload") => {
                        let obj = &mut self.objects[obj_id.0];
                        obj.preload = PathLattice::Unknown;
                        obj.ever_preload = PathLattice::Unknown;
                    }
                    Some("webPreferences") => {
                        let obj = &mut self.objects[obj_id.0];
                        obj.web_prefs = Val::Unknown;
                        obj.ever_web_prefs = Val::Unknown;
                    }
                    Some(other) => {
                        let obj = &mut self.objects[obj_id.0];
                        obj.props.insert(other.to_owned(), Val::Unknown);
                        obj.ever_props.insert(other.to_owned(), Val::Unknown);
                    }
                    None => self.taint_obj(obj_id),
                }
            }
            Val::MaybeObjs(ids) => {
                for id in ids {
                    self.taint_obj(id);
                }
                if matches!(
                    prop_name.as_deref(),
                    Some("preload" | "webPreferences") | None
                ) {
                    self.saw_global_unresolvable = true;
                }
            }
            Val::LocalParam | Val::Nullish | Val::Null => {}
            Val::PathModule | Val::PathPosixModule => {
                self.path_module_mutated = true;
                self.invalidate_local_ret_exprs_all();
            }
            Val::RequireCache => {
                self.cache_mutated = true;
                if let Some(key) = prop_name.as_deref() {
                    if let Some(rel) = key.strip_prefix("__archive_abs__/") {
                        if self.branch_depth == 0 && self.fn_ret_stack.is_empty() {
                            let cjs_key = canonical_module_cache_key_for_format(rel, None, false);
                            self.loaded_modules.remove(&cjs_key);
                        } else {
                            self.saw_global_unresolvable = true;
                        }
                        return;
                    }
                }
                self.saw_global_unresolvable = true;
            }
            _ => {
                self.taint_referenced_objs_in_expr(obj_expr, env);
                if matches!(prop_name.as_deref(), Some("preload" | "webPreferences")) {
                    self.saw_global_unresolvable = true;
                }
            }
        }
    }

    fn assign_ident_name(&mut self, name: &str, rhs_val: Val, env: EnvId) {
        let weak = self.is_weak_ctx();
        if let Some(slot) = self.lookup_slot(env, name) {
            if let Some((_, start_slot_count, local_map, _, _)) = self.fn_ret_stack.last_mut() {
                if slot.0 >= *start_slot_count {
                    local_map.insert(slot, RetExpr::Dynamic);
                }
            }
            self.slots[slot.0].assign(rhs_val, weak);
        } else {
            match name {
                "__dirname" => {
                    self.dirname_mutated = true;
                    self.invalidate_local_ret_exprs_all();
                }
                "path" => {
                    self.path_module_mutated = true;
                    self.invalidate_local_ret_exprs_all();
                }
                "BrowserWindow" => {
                    self.saw_global_unresolvable = true;
                }
                _ => {
                    // Sloppy-mode unqualified assignment writes directly onto `globalThis[name]`.
                    let g_id = self.global_obj;
                    self.objects[g_id.0].record_nested(&rhs_val);
                    let next_prop = if weak {
                        self.objects[g_id.0]
                            .props
                            .get(name)
                            .map(|old| old.join_branch(&rhs_val))
                            .unwrap_or_else(|| Val::Absent.join_branch(&rhs_val))
                    } else {
                        rhs_val.clone()
                    };
                    self.objects[g_id.0]
                        .props
                        .insert(name.to_owned(), next_prop);
                    let next_ever = self.objects[g_id.0]
                        .ever_props
                        .get(name)
                        .map(|old| old.join_weak(&rhs_val))
                        .unwrap_or(rhs_val);
                    self.objects[g_id.0]
                        .ever_props
                        .insert(name.to_owned(), next_ever);
                }
            }
        }
    }

    fn eval_assignment_target_maybe_default(
        &mut self,
        elem: &AssignmentTargetMaybeDefault<'_>,
        val: Val,
        env: EnvId,
    ) {
        match elem {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(with_def) => {
                if is_definitely_defined(&val) {
                    self.eval_assignment_target(&with_def.binding, val, env);
                } else if matches!(val, Val::Absent | Val::Nullish) {
                    let default_val = self.eval_expr(&with_def.init, env);
                    self.eval_assignment_target(&with_def.binding, default_val, env);
                } else {
                    self.branch_depth += 1;
                    let default_val = self.eval_expr(&with_def.init, env);
                    self.branch_depth -= 1;
                    let effective = val.join_branch(&default_val);
                    self.eval_assignment_target(&with_def.binding, effective, env);
                }
            }
            other => {
                if let Some(target) = other.as_assignment_target() {
                    self.eval_assignment_target(target, val, env);
                }
            }
        }
    }

    fn eval_assignment_target(&mut self, target: &AssignmentTarget<'_>, rhs_val: Val, env: EnvId) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.assign_ident_name(id.name.as_str(), rhs_val, env);
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                self.eval_member_write(
                    &m.object,
                    Some(m.property.name.as_str().to_owned()),
                    rhs_val,
                    env,
                );
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let prop = self.eval_string_expr(&m.expression, env);
                self.eval_member_write(&m.object, prop, rhs_val, env);
            }
            AssignmentTarget::PrivateFieldExpression(m) => {
                self.eval_member_write(&m.object, None, rhs_val, env);
            }
            AssignmentTarget::ArrayAssignmentTarget(arr) => {
                self.check_destructured_iterable(&rhs_val);
                for (idx, elem_opt) in arr.elements.iter().enumerate() {
                    if let Some(elem) = elem_opt {
                        let ev = self.iteration_element(&rhs_val, idx);
                        self.eval_assignment_target_maybe_default(elem, ev, env);
                    }
                }
                if let Some(rest) = &arr.rest {
                    let skip = arr.elements.len();
                    let rest_val = match &rhs_val {
                        Val::Obj(src_id) => {
                            if self.objects[src_id.0].tainted {
                                let mut all = Vec::new();
                                self.collect_obj_descendants(*src_id, false, &mut all);
                                if all.is_empty() {
                                    Val::Unknown
                                } else {
                                    Val::MaybeObjs(all)
                                }
                            } else {
                                let mut rest_state = ObjState::empty(None);
                                rest_state.array_len = self.objects[src_id.0]
                                    .array_len
                                    .map(|n| n.saturating_sub(skip));
                                let src_props = self.objects[src_id.0].props.clone();
                                for (k, v) in src_props {
                                    if let Ok(n) = k.parse::<usize>() {
                                        if n >= skip {
                                            rest_state.record_nested(&v);
                                            rest_state.props.insert((n - skip).to_string(), v);
                                        }
                                    }
                                }
                                rest_state.finalize_fresh();
                                Val::Obj(self.alloc_obj(rest_state))
                            }
                        }
                        Val::MaybeObjs(ids) => {
                            let mut all = Vec::new();
                            for &id in ids {
                                self.collect_obj_descendants(id, true, &mut all);
                            }
                            if all.is_empty() {
                                Val::Unknown
                            } else {
                                Val::MaybeObjs(all)
                            }
                        }
                        _ => Val::Unknown,
                    };
                    self.eval_assignment_target(&rest.target, rest_val, env);
                }
            }
            AssignmentTarget::ObjectAssignmentTarget(obj) => {
                let mut excluded_keys: HashSet<String> = HashSet::new();
                let mut had_unknown_key = false;
                for prop in &obj.properties {
                    match prop {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                            let key = p.binding.name.as_str();
                            excluded_keys.insert(key.to_owned());
                            let mut pv = self.eval_member_read(rhs_val.clone(), Some(key));
                            if let Some(init) = &p.init {
                                if is_definitely_defined(&pv) {
                                    // Defined property never evaluates destructuring default!
                                } else if matches!(pv, Val::Absent | Val::Nullish) {
                                    pv = self.eval_expr(init, env);
                                } else {
                                    self.branch_depth += 1;
                                    let dv = self.eval_expr(init, env);
                                    self.branch_depth -= 1;
                                    pv = pv.join_branch(&dv);
                                }
                            }
                            self.assign_ident_name(key, pv, env);
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            let key = self.eval_property_key(&p.name, env);
                            match &key {
                                Some(k) => {
                                    excluded_keys.insert(k.clone());
                                }
                                None => {
                                    had_unknown_key = true;
                                }
                            }
                            let pv = self.eval_member_read(rhs_val.clone(), key.as_deref());
                            self.eval_assignment_target_maybe_default(&p.binding, pv, env);
                        }
                    }
                }
                if let Some(rest) = &obj.rest {
                    let rest_val = match &rhs_val {
                        Val::Obj(src_id) => {
                            let src_tainted = self.objects[src_id.0].tainted;
                            let mut rest_state = ObjState::empty(None);
                            if src_tainted || had_unknown_key {
                                rest_state.tainted = true;
                                rest_state.preload = PathLattice::Unknown;
                                rest_state.web_prefs = Val::Unknown;
                                let mut kids = Vec::new();
                                self.collect_obj_descendants(*src_id, false, &mut kids);
                                rest_state.nested_objs = kids;
                            } else {
                                if !excluded_keys.contains("preload") {
                                    rest_state.preload =
                                        self.resolve_obj_own_preload(*src_id, false);
                                }
                                if !excluded_keys.contains("webPreferences") {
                                    let wp = self.resolve_obj_own_web_prefs(*src_id, false);
                                    rest_state.record_nested(&wp);
                                    rest_state.web_prefs = wp;
                                }
                                let src_props = self.objects[src_id.0].props.clone();
                                for (k, v) in src_props {
                                    if !excluded_keys.contains(&k) {
                                        rest_state.record_nested(&v);
                                        rest_state.props.insert(k, v);
                                    }
                                }
                            }
                            rest_state.finalize_fresh();
                            Val::Obj(self.alloc_obj(rest_state))
                        }
                        Val::MaybeObjs(ids) => {
                            let mut all = Vec::new();
                            for &id in ids {
                                self.collect_obj_descendants(id, true, &mut all);
                            }
                            if all.is_empty() {
                                Val::Unknown
                            } else {
                                Val::MaybeObjs(all)
                            }
                        }
                        _ => Val::Unknown,
                    };
                    self.eval_assignment_target(&rest.target, rest_val, env);
                }
            }
            AssignmentTarget::TSAsExpression(_)
            | AssignmentTarget::TSSatisfiesExpression(_)
            | AssignmentTarget::TSNonNullExpression(_)
            | AssignmentTarget::TSTypeAssertion(_) => {
                self.saw_global_unresolvable = true;
            }
        }
    }

    fn eval_expr(&mut self, expr: &Expression<'_>, env: EnvId) -> Val {
        match expr {
            Expression::NullLiteral(_) => Val::Null,
            Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::BigIntLiteral(_) => Val::PrimitiveNonUndefined,
            Expression::ParenthesizedExpression(p) => self.eval_expr(&p.expression, env),
            Expression::TSAsExpression(t) => self.eval_expr(&t.expression, env),
            Expression::TSSatisfiesExpression(t) => self.eval_expr(&t.expression, env),
            Expression::TSNonNullExpression(t) => self.eval_expr(&t.expression, env),
            Expression::TSTypeAssertion(t) => self.eval_expr(&t.expression, env),
            Expression::TSInstantiationExpression(t) => self.eval_expr(&t.expression, env),

            Expression::StringLiteral(s) => s
                .value
                .as_str()
                .map(|v| Val::RawString(v.to_owned()))
                .unwrap_or(Val::Unknown),

            Expression::TemplateLiteral(t) => {
                if t.expressions.is_empty() && t.quasis.len() == 1 {
                    return t.quasis[0]
                        .value
                        .cooked
                        .as_ref()
                        .and_then(|c| c.as_str())
                        .map(|v| Val::RawString(v.to_owned()))
                        .unwrap_or(Val::Unknown);
                }
                if t.expressions.len() == 1
                    && t.quasis.len() == 2
                    && self.is_unshadowed_dirname(&t.expressions[0], env)
                {
                    let prefix = t.quasis[0]
                        .value
                        .cooked
                        .as_ref()
                        .and_then(|c| c.as_str())
                        .unwrap_or("");
                    let suffix = t.quasis[1]
                        .value
                        .cooked
                        .as_ref()
                        .and_then(|c| c.as_str())
                        .unwrap_or("");
                    if prefix.is_empty() && (suffix.starts_with('/') || suffix.starts_with('\\')) {
                        return normalize_archive_rel_path(&self.main_dir, suffix)
                            .map(Val::KnownPath)
                            .unwrap_or(Val::Unknown);
                    }
                }
                for e in &t.expressions {
                    let _ = self.eval_expr(e, env);
                }
                Val::Unknown
            }

            Expression::TaggedTemplateExpression(t) => {
                let (tag_val, _, recv_val) = self.eval_chain_inner_with_recv(&t.tag, env);
                if let Some(rv) = &recv_val {
                    self.taint_val(rv);
                    if matches!(rv, Val::Unknown)
                        && !self.expr_is_unresolved_global_chain(&t.tag, env)
                    {
                        self.taint_escaped_outer_objs();
                    }
                }
                for e in &t.quasi.expressions {
                    let v = self.eval_expr(e, env);
                    self.taint_val(&v);
                    self.mark_val_fns_escaped(&v);
                }
                match tag_val {
                    Val::Fn(fid) => {
                        self.mark_fn_escaped(fid);
                        self.resolve_fn_return(fid, &mut HashSet::new())
                    }
                    _ => Val::Unknown,
                }
            }

            Expression::BinaryExpression(b) => {
                if b.operator == BinaryOperator::Addition {
                    if self.is_unshadowed_dirname(&b.left, env) {
                        if let Some(rhs) = self.eval_string_expr(&b.right, env) {
                            if rhs.starts_with('/') || rhs.starts_with('\\') {
                                return normalize_archive_rel_path(&self.main_dir, &rhs)
                                    .map(Val::KnownPath)
                                    .unwrap_or(Val::Unknown);
                            }
                            return Val::Unknown;
                        }
                    }
                    let lv = self.eval_expr(&b.left, env);
                    let rv = self.eval_expr(&b.right, env);
                    if let (Val::RawString(a), Val::RawString(c)) = (lv, rv) {
                        return Val::RawString(format!("{a}{c}"));
                    }
                    return Val::Unknown;
                }
                let _ = self.eval_expr(&b.left, env);
                let _ = self.eval_expr(&b.right, env);
                Val::Unknown
            }

            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if let Some(slot) = self.lookup_slot(env, name) {
                    if let Some((_, start_slot_count, _, read_outer, _)) =
                        self.fn_ret_stack.last_mut()
                    {
                        if slot.0 < *start_slot_count && !read_outer.contains(&slot) {
                            read_outer.push(slot);
                        }
                    }
                    return self.slots[slot.0].current.clone();
                }
                if name == "undefined" {
                    return Val::Nullish;
                }
                if name == "BrowserWindow" {
                    return Val::BrowserWindowCtor;
                }
                if name == "Reflect" {
                    return Val::ReflectModule;
                }
                if name == "Function" {
                    return Val::FunctionModule;
                }
                if name == "process" {
                    return Val::ProcessModule;
                }
                if name == "__filename" {
                    return Val::KnownPath(self.current_file_rel.clone());
                }
                if name == "__dirname" {
                    return if self.dirname_mutated {
                        Val::Unknown
                    } else {
                        Val::KnownPath(self.main_dir.clone())
                    };
                }
                if name == "globalThis" || name == "global" {
                    return Val::Obj(self.global_obj);
                }
                if name == "path" {
                    return if self.path_module_mutated {
                        Val::Unknown
                    } else {
                        Val::PathModule
                    };
                }
                let global_val = self.eval_member_read(Val::Obj(self.global_obj), Some(name));
                if !matches!(global_val, Val::Absent) {
                    return global_val;
                }
                match name {
                    "Array" => Val::Native(NativeApi::Array),
                    "app" => Val::Native(NativeApi::ElectronApp),
                    _ => Val::Unknown,
                }
            }

            Expression::ImportMeta(_) => Val::ImportMetaObj,

            Expression::ObjectExpression(obj) => self.eval_object_literal(obj, env),
            Expression::ArrayExpression(arr) => self.eval_array_literal(arr, env),

            Expression::StaticMemberExpression(m) => {
                let base = self.eval_expr(&m.object, env);
                let prop = m.property.name.as_str();
                self.eval_member_read_mut(base, Some(prop))
            }

            Expression::ComputedMemberExpression(m) => {
                let base = self.eval_expr(&m.object, env);
                let prop = self.eval_string_expr(&m.expression, env);
                self.eval_member_read_mut(base, prop.as_deref())
            }

            Expression::ImportExpression(imp) => {
                if let Some(spec) = self.eval_string_expr(&imp.source, env) {
                    if matches!(
                        spec.as_str(),
                        "electron"
                            | "path"
                            | "node:path"
                            | "path/win32"
                            | "node:path/win32"
                            | "path/posix"
                            | "node:path/posix"
                    ) || is_node_builtin_specifier(&spec)
                    {
                        return Val::Unknown;
                    }
                    let cur_dir = self.main_dir.clone();
                    if let Some(info) = self.load_archive_module_from(&cur_dir, &spec, true) {
                        return self.esm_namespace_val_of(&info);
                    }
                    return Val::Unknown;
                }
                let _ = self.eval_expr(&imp.source, env);
                self.saw_global_unresolvable = true;
                Val::Unknown
            }

            Expression::ChainExpression(c) => self.eval_chain_element(&c.expression, env).0,

            Expression::CallExpression(call) => self.eval_call(call, env),
            Expression::NewExpression(n) => self.eval_new(n, env),

            Expression::AssignmentExpression(a) => {
                let is_logical = matches!(
                    a.operator,
                    AssignmentOperator::LogicalAnd
                        | AssignmentOperator::LogicalOr
                        | AssignmentOperator::LogicalNullish
                );
                if is_logical {
                    self.branch_depth += 1;
                }
                let rhs = self.eval_expr(&a.right, env);
                let effective = if a.operator == AssignmentOperator::Assign || is_logical {
                    rhs
                } else {
                    Val::Unknown
                };
                match &a.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => {
                        if let Some(slot) = self.lookup_slot(env, id.name.as_str()) {
                            if a.operator == AssignmentOperator::Assign {
                                self.record_local_slot_expr(slot, &a.right, &effective, env);
                            } else if let Some((_, start_slot_count, local_map, _, _)) =
                                self.fn_ret_stack.last_mut()
                            {
                                if slot.0 >= *start_slot_count {
                                    local_map.insert(slot, RetExpr::Dynamic);
                                }
                            }
                            let weak = self.is_weak_ctx();
                            self.slots[slot.0].assign(effective.clone(), weak);
                        } else {
                            self.assign_ident_name(id.name.as_str(), effective.clone(), env);
                        }
                    }
                    other => {
                        self.eval_assignment_target(other, effective.clone(), env);
                    }
                }
                if is_logical {
                    self.branch_depth -= 1;
                }
                effective
            }

            Expression::UnaryExpression(u) => {
                if u.operator == UnaryOperator::Void {
                    let _ = self.eval_expr(&u.argument, env);
                    return Val::Nullish;
                }
                if u.operator == UnaryOperator::Delete {
                    match unwrap_paren(&u.argument) {
                        Expression::StaticMemberExpression(m) => {
                            self.eval_delete_target(
                                &m.object,
                                None,
                                Some(m.property.name.as_str().to_owned()),
                                m.optional,
                                false,
                                env,
                            );
                            return Val::Unknown;
                        }
                        Expression::ComputedMemberExpression(m) => {
                            self.eval_delete_target(
                                &m.object,
                                Some(&m.expression),
                                None,
                                m.optional,
                                false,
                                env,
                            );
                            return Val::Unknown;
                        }
                        Expression::ChainExpression(c) => {
                            match &c.expression {
                                ChainElement::StaticMemberExpression(m) => {
                                    self.eval_delete_target(
                                        &m.object,
                                        None,
                                        Some(m.property.name.as_str().to_owned()),
                                        m.optional,
                                        true,
                                        env,
                                    );
                                }
                                ChainElement::ComputedMemberExpression(m) => {
                                    self.eval_delete_target(
                                        &m.object,
                                        Some(&m.expression),
                                        None,
                                        m.optional,
                                        true,
                                        env,
                                    );
                                }
                                other => {
                                    let _ = self.eval_chain_element(other, env);
                                }
                            }
                            return Val::Unknown;
                        }
                        _ => {}
                    }
                }
                let _ = self.eval_expr(&u.argument, env);
                Val::Unknown
            }

            Expression::ConditionalExpression(c) => {
                let _ = self.eval_expr(&c.test, env);
                self.branch_depth += 1;
                let a = self.eval_expr(&c.consequent, env);
                let b = self.eval_expr(&c.alternate, env);
                self.branch_depth -= 1;
                a.join_branch(&b)
            }

            Expression::LogicalExpression(l) => {
                let lhs_truthy = self.static_expr_truthiness(&l.left, env);
                let a = self.eval_expr(&l.left, env);
                match l.operator {
                    LogicalOperator::And => {
                        if lhs_truthy == Some(false) {
                            return a;
                        }
                        if lhs_truthy == Some(true) {
                            return self.eval_expr(&l.right, env);
                        }
                    }
                    LogicalOperator::Or => {
                        if lhs_truthy == Some(true) {
                            return a;
                        }
                        if lhs_truthy == Some(false) {
                            return self.eval_expr(&l.right, env);
                        }
                    }
                    LogicalOperator::Coalesce => {
                        if is_definitely_non_nullish(&a) {
                            return a;
                        }
                        if is_nullish(&a) {
                            return self.eval_expr(&l.right, env);
                        }
                    }
                }
                self.branch_depth += 1;
                let b = self.eval_expr(&l.right, env);
                self.branch_depth -= 1;
                a.join_branch(&b)
            }

            Expression::SequenceExpression(s) => {
                let mut last = Val::Absent;
                for e in &s.expressions {
                    last = self.eval_expr(e, env);
                }
                last
            }

            Expression::ArrowFunctionExpression(arrow) => Val::Fn(self.eval_arrow(arrow, env)),
            Expression::FunctionExpression(f) => {
                if let Some(body) = &f.body {
                    Val::Fn(self.eval_function_body(&f.params, body, env, None, f.generator))
                } else {
                    Val::Unknown
                }
            }
            Expression::ClassExpression(c) => self.eval_class(c, env),
            Expression::AwaitExpression(a) => self.eval_expr(&a.argument, env),
            Expression::YieldExpression(y) => {
                if let Some(arg) = &y.argument {
                    let yv = self.eval_expr(arg, env);
                    if y.delegate {
                        self.consume_spread(&yv);
                    }
                }
                Val::Unknown
            }
            _ => Val::Unknown,
        }
    }

    fn finish(self) -> MainPreloadScan {
        let mut scan = MainPreloadScan {
            resolved_targets: Vec::new(),
            saw_unresolvable: self.saw_global_unresolvable,
        };
        let mut must_targets: Vec<String> = Vec::new();

        let mut push_preload = |val: PathLattice, is_must: bool| match val {
            PathLattice::Absent => {}
            PathLattice::Unknown => scan.saw_unresolvable = true,
            PathLattice::Known(path) => {
                if !scan
                    .resolved_targets
                    .iter()
                    .any(|existing| existing == &path)
                {
                    scan.resolved_targets.push(path.clone());
                }
                if is_must && !must_targets.iter().any(|existing| existing == &path) {
                    must_targets.push(path);
                }
            }
        };

        // 1. Collect all top-level (and loaded child module top-level) windows.
        for (val, is_must) in &self.window_preloads {
            push_preload(val.clone(), *is_must);
        }
        for (dv, is_must) in &self.deferred_windows {
            let resolved = self.extract_deferred_window_preload(dv);
            push_preload(resolved, *is_must);
        }

        // 2. Compute BOTH `may` reachability (every potentially executed function) and `must`
        //    reachability (functions guaranteed to be invoked on unconditional paths).
        let mut may_reachable: HashSet<FnId> = HashSet::new();
        let mut may_stack: Vec<FnId> = self.root_reachable_fns.keys().copied().collect();
        while let Some(fid) = may_stack.pop() {
            if !may_reachable.insert(fid) {
                continue;
            }
            if let Some(info) = self.fns.get(fid.0) {
                for &(callee, _) in &info.callees {
                    if !may_reachable.contains(&callee) {
                        may_stack.push(callee);
                    }
                }
            }
        }

        let mut must_reachable: HashSet<FnId> = HashSet::new();
        let mut must_stack: Vec<FnId> = self
            .root_reachable_fns
            .iter()
            .filter_map(|(&fid, &is_must)| is_must.then_some(fid))
            .collect();
        while let Some(fid) = must_stack.pop() {
            if !must_reachable.insert(fid) {
                continue;
            }
            if let Some(info) = self.fns.get(fid.0) {
                for &(callee, is_must_edge) in &info.callees {
                    if is_must_edge && !must_reachable.contains(&callee) {
                        must_stack.push(callee);
                    }
                }
            }
        }

        for fid in may_reachable {
            let fn_is_must = must_reachable.contains(&fid);
            if let Some(info) = self.fns.get(fid.0) {
                for (val, is_must_win) in &info.window_preloads {
                    push_preload(val.clone(), fn_is_must && *is_must_win);
                }
                for (dv, is_must_win) in &info.deferred_windows {
                    let resolved = self.extract_deferred_window_preload(dv);
                    push_preload(resolved, fn_is_must && *is_must_win);
                }
            }
        }

        // Fail closed on zero guaranteed windows: if every discovered window only lives behind a
        // conditional/uncertain branch (e.g. `if (process.env.FEATURE) test()`), we cannot certify
        // that runtime constructs that window!
        if must_targets.is_empty() && !scan.resolved_targets.is_empty() {
            scan.saw_unresolvable = true;
        }

        scan
    }
}

fn ancestor_dirs_rel(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = dir;
    loop {
        out.push(cur.to_owned());
        if cur.is_empty() {
            break;
        }
        cur = cur.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
    }
    out
}

fn nearest_pkg_type_is_module(parsed: &asar_core::ParsedAsar, rel_path: &str) -> bool {
    let dir = rel_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    for anc in ancestor_dirs_rel(dir) {
        let pkg_key = if anc.is_empty() {
            "package.json".to_owned()
        } else {
            format!("{anc}/package.json")
        };
        if let Ok(raw) = parsed.read_entry_utf8(&pkg_key) {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) {
                return json.get("type").and_then(|v| v.as_str()) == Some("module");
            }
            return false;
        }
    }
    false
}

fn is_program_esm(
    rel_path: &str,
    program: &Program<'_>,
    archive: Option<&asar_core::ParsedAsar>,
) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    if lower.ends_with(".mjs") {
        return true;
    }
    if lower.ends_with(".cjs") {
        return false;
    }
    let has_esm_syntax = program.body.iter().any(|s| {
        matches!(
            s,
            Statement::ImportDeclaration(_)
                | Statement::ExportDeclaration(_)
                | Statement::ExportDefaultDeclaration(_)
                | Statement::ExportNamedDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportAllDeclaration(_)
        )
    });
    if has_esm_syntax {
        return true;
    }
    archive.is_some_and(|a| nearest_pkg_type_is_module(a, rel_path))
}

fn scan_main_js_preload_references_in_archive(
    main_rel: &str,
    source: &str,
    main_dir: &str,
    archive: Option<&asar_core::ParsedAsar>,
) -> MainPreloadScan {
    let allocator = Allocator::default();
    let Some(program) = parse_js(&allocator, source) else {
        return MainPreloadScan {
            resolved_targets: Vec::new(),
            saw_unresolvable: true,
        };
    };
    let main_is_esm = is_program_esm(main_rel, &program, archive);
    let mut analyzer = PreloadAnalyzer::new_in_archive(main_rel, main_dir, main_is_esm, archive);
    let _ = analyzer.eval_stmts(&program.body, EnvId(0));
    analyzer.finish()
}

/// Node.js `LOAD_AS_FILE(M)` followed by `LOAD_INDEX(M)` (does NOT inspect `M/package.json`).
fn resolve_file_or_index(
    parsed: &asar_core::ParsedAsar,
    base_dir: &str,
    raw_spec: &str,
) -> Option<String> {
    let cleaned = raw_spec.trim().replace('\\', "/");
    if cleaned.is_empty() {
        return None;
    }
    let norm = if cleaned == "." {
        base_dir.to_owned()
    } else {
        normalize_archive_rel_path(base_dir, &cleaned)?
    };
    if !norm.is_empty() {
        if parsed.read_entry_utf8(&norm).is_ok() {
            return Some(norm);
        }
        for ext in [".js", ".json"] {
            let with_ext = format!("{norm}{ext}");
            if parsed.read_entry_utf8(&with_ext).is_ok() {
                return Some(with_ext);
            }
        }
    }
    for idx_name in ["index.js", "index.json"] {
        let dir_index = if norm.is_empty() {
            idx_name.to_owned()
        } else {
            format!("{norm}/{idx_name}")
        };
        if parsed.read_entry_utf8(&dir_index).is_ok() {
            return Some(dir_index);
        }
    }
    None
}

fn resolve_main_js_entry(parsed: &asar_core::ParsedAsar) -> (bool, Option<(String, String)>) {
    let declared_main = parsed
        .read_entry_utf8("package.json")
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|json| {
            json.get("main")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().replace('\\', "/"))
        })
        .filter(|s| !s.is_empty());

    let declared_present = declared_main.is_some();
    // Per Node.js `LOAD_AS_DIRECTORY(root)`, root `package.json`'s `"main"` resolves via
    // `LOAD_AS_FILE(M)` then `LOAD_INDEX(M)` (it does NOT recursively load a nested `M/package.json`).
    let target_spec = declared_main.as_deref().unwrap_or("index.js");
    if let Some(rel) = resolve_file_or_index(parsed, "", target_spec) {
        if let Ok(src) = parsed.read_entry_utf8(&rel) {
            return (declared_present, Some((rel, src)));
        }
    }
    (declared_present, None)
}

/// Locate the unique primary preload entrypoint inside an Antigravity `app.asar`.
/// Fails closed (`MissingPreloadEntrypoint` / `AmbiguousPreloadEntrypoints`) unless a single
/// unambiguous archive entrypoint can be proven for all reachable `BrowserWindow` constructions.
pub fn find_primary_preload_entry(asar_bytes: &[u8]) -> Result<(String, String)> {
    resolve_preload_entry(&parse_asar_bytes(asar_bytes.to_vec())?)
}

pub(crate) fn resolve_preload_entry(parsed: &asar_core::ParsedAsar) -> Result<(String, String)> {
    let mut js_entries: Vec<String> = parsed
        .list_entries()?
        .into_iter()
        .filter(|e| !e.unpacked && !e.is_symlink)
        .map(|e| e.relative_path)
        .filter(|rel| {
            let lower = rel.to_ascii_lowercase();
            !lower.starts_with("node_modules/")
                && !lower.contains("/node_modules/")
                && (lower.ends_with(".js") || lower.ends_with(".cjs") || lower.ends_with(".mjs"))
        })
        .collect();
    js_entries.sort();

    let mut candidates: Vec<String> = js_entries
        .iter()
        .filter(|rel| {
            let lower = rel.to_ascii_lowercase();
            lower == "preload.js" || lower.ends_with("/preload.js")
        })
        .cloned()
        .collect();
    candidates.sort();

    let (declared_main_present, main_entry) = resolve_main_js_entry(&parsed);

    let chosen = if let Some((main_rel, main_src)) = main_entry {
        let main_dir = main_rel.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        let scan = scan_main_js_preload_references_in_archive(
            &main_rel,
            &main_src,
            main_dir,
            Some(&parsed),
        );
        if scan.saw_unresolvable || scan.resolved_targets.len() != 1 {
            if !scan.saw_unresolvable && scan.resolved_targets.is_empty() && candidates.is_empty() {
                return Err(AntigravityError::MissingPreloadEntrypoint);
            }
            return Err(AntigravityError::AmbiguousPreloadEntrypoints(
                if candidates.is_empty() {
                    main_rel
                } else {
                    candidates.join(", ")
                },
            ));
        }
        let target = &scan.resolved_targets[0];
        let matched: Vec<String> = js_entries
            .iter()
            .filter(|entry| entry.as_str() == target.as_str())
            .cloned()
            .collect();
        if matched.len() == 1 {
            matched[0].clone()
        } else if candidates.is_empty() {
            return Err(AntigravityError::MissingPreloadEntrypoint);
        } else {
            return Err(AntigravityError::AmbiguousPreloadEntrypoints(
                candidates.join(", "),
            ));
        }
    } else if declared_main_present {
        if candidates.is_empty() {
            return Err(AntigravityError::MissingPreloadEntrypoint);
        }
        return Err(AntigravityError::AmbiguousPreloadEntrypoints(
            candidates.join(", "),
        ));
    } else if candidates.is_empty() {
        return Err(AntigravityError::MissingPreloadEntrypoint);
    } else if candidates.len() == 1 {
        candidates.remove(0)
    } else {
        return Err(AntigravityError::AmbiguousPreloadEntrypoints(
            candidates.join(", "),
        ));
    };

    let source = parsed.read_entry_utf8(&chosen)?;
    Ok((chosen, source))
}
