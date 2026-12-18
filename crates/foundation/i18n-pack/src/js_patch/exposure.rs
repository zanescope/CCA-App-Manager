//! Exposure of values reachable by omitted code. Compute this closure while
//! the forward graph is live. Only the final protection pass consumes it.
use super::*;

pub(super) struct ExposureInputs<'a> {
    pub forward: &'a Adjacency,
    pub omitted: &'a NodeSet,
    pub alloc_writes: &'a Adjacency,
    pub copies: &'a HashSet<(usize, usize)>,
    pub ops: &'a BuiltinOps,
    pub matched: &'a [bool],
    pub sealed_writes: &'a ValueEdges,
}

impl KeyTaintAnalyzer {
    pub(super) fn allocation_writes(
        &self,
        dynamic: &PropertyEdges,
        sealed: &ValueEdges,
        writes_protected: bool,
    ) -> Adjacency {
        // Both omitted consumers and unresolved call arguments require the
        // complete write relation, including writes beyond fixed-point caps.
        Adjacency::build(self.pts.len(), |add| {
            for (value, obj) in self.prop_writes.endpoints().chain(sealed.iter()) {
                for &alloc in &self.pts.values(obj) {
                    add(alloc, value);
                }
            }
            for (value, alloc) in dynamic.endpoints() {
                if !writes_protected || !self.pts.is_empty_at(value) {
                    add(alloc, value);
                }
            }
        })
    }

    pub(super) fn omitted_exposure(&self, inputs: ExposureInputs<'_>) -> (NodeSet, bool) {
        let ExposureInputs {
            forward: fwd_op,
            omitted: is_omitted_nm_val,
            alloc_writes: alloc_writes_map,
            copies: copied_values_by_target,
            ops: builtin_ops,
            matched: builtin_matched,
            sealed_writes,
        } = inputs;
        let n_nodes = self.pts.len();
        // Following transitive re-exports can turn an initially bounded
        // omission into an unbounded one. Keep that change local: the earlier
        // incomplete-source guard must still see the original classification.
        let mut unbounded = self.omitted_nm_unbounded;
        let mut bounded_target_mods: HashSet<usize> = HashSet::new();
        if !unbounded {
            let mut visited_bounded: HashSet<String> = HashSet::new();
            let mut queue: Vec<String> =
                self.bounded_omitted_reached_files.iter().cloned().collect();
            while let Some(omitted_file) = queue.pop() {
                if !visited_bounded.insert(omitted_file.clone()) {
                    continue;
                }
                let Some(specs) = self.bounded_omitted_imports.get(&omitted_file).cloned() else {
                    unbounded = true;
                    break;
                };
                let dir = omitted_file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                for (spec, is_esm) in specs {
                    if is_node_builtin_specifier(&spec) {
                        continue;
                    }
                    let res = self.resolver.resolve_specifier(dir, &spec, is_esm);
                    match res {
                        ResolveOutcome::Found(target_path) => {
                            if let Some(m_idx) = self.lookup_exact_module(&target_path) {
                                if self.modules[m_idx].parse_failed {
                                    unbounded = true;
                                    break;
                                }
                                bounded_target_mods.insert(m_idx);
                            } else {
                                unbounded = true;
                                break;
                            }
                        }
                        ResolveOutcome::NodeBuiltin(_) => {}
                        ResolveOutcome::Omitted { target, .. } => {
                            if let Some(next_key) = self.lookup_bounded_omitted_key(&target) {
                                queue.push(next_key);
                            } else {
                                unbounded = true;
                                break;
                            }
                        }
                        ResolveOutcome::NotFound => {
                            unbounded = true;
                            break;
                        }
                    }
                }
                if unbounded {
                    break;
                }
            }
        }

        let mut escape_roots: Vec<usize> = Vec::new();
        // Static imports bound module loading, but an omitted script can always read
        // published realm properties, including through a bare identifier.
        escape_roots.extend(self.globals.get("globalThis").copied());
        if unbounded {
            escape_roots.extend(self.globals.values().copied());
            for m in &self.modules {
                if !m.read_only {
                    escape_roots.push(m.cjs_exports_node);
                    escape_roots.push(m.esm_ns_alloc);
                    if let Some(ov) = m.esm_module_exports_override {
                        escape_roots.push(ov);
                    }
                }
            }
        } else {
            for m_idx in bounded_target_mods {
                if let Some(m) = self.modules.get(m_idx) {
                    escape_roots.push(m.cjs_exports_node);
                    escape_roots.push(m.esm_ns_alloc);
                    if let Some(ov) = m.esm_module_exports_override {
                        escape_roots.push(ov);
                    }
                }
            }
        }
        if !is_omitted_nm_val.is_empty() {
            for call in self.pending_calls.iter_without_keys() {
                let hits_omitted_callee = is_omitted_nm_val.contains(call.callee)
                    || call
                        .receiver
                        .is_some_and(|rn| is_omitted_nm_val.contains(rn));
                if hits_omitted_callee {
                    escape_roots.extend(call.raw_args.iter().map(|(arg, _)| arg));
                }
            }
        }
        // The omitted consumer can read exposed values and supply its own objects or
        // callbacks as function inputs. Follow both directions to a fixed point: a callback
        // can receive another function whose return values and callback arguments also escape.
        #[derive(Clone, Copy)]
        enum Flow {
            Exposed(usize),
            Supplied(usize),
        }
        let exposures_by_input = Adjacency::build(n_nodes, |add| {
            for call in self.pending_calls.iter_without_keys() {
                // Bypass only the private receiver -> callee hop. Never
                // expose arguments of unrelated calls sharing the slot.
                let input = if self.empty_member_callee == Some(call.callee) {
                    call.receiver.expect("private member call has a receiver")
                } else {
                    call.callee
                };
                for (arg, _) in call.raw_args.iter() {
                    add(input, arg);
                }
            }
            for (value, object) in self.prop_writes.endpoints().chain(sealed_writes.iter()) {
                add(object, value);
            }
            // A target or callback supplied by omitted code has no concrete allocation here.
            // Describe what the caller receives even when ordinary points-to dispatch cannot run.
            for &(target, value) in copied_values_by_target {
                add(target, value);
            }
            for (idx, op) in builtin_ops.iter().enumerate() {
                match &op {
                    PendingBuiltinOp::FnCall {
                        recv,
                        this_arg,
                        shifted_raw_args,
                        ..
                    }
                    | PendingBuiltinOp::FnBind {
                        recv,
                        this_arg,
                        shifted_raw_args,
                        ..
                    } => {
                        if let Some(arg) = this_arg {
                            add(*recv, *arg);
                        }
                        for &(arg, _) in shifted_raw_args.iter() {
                            add(*recv, arg);
                        }
                    }
                    PendingBuiltinOp::FnApply {
                        recv,
                        this_arg,
                        args_arr,
                        ..
                    } => {
                        if let Some(arg) = this_arg {
                            add(*recv, *arg);
                        }
                        if let Some(arg) = args_arr {
                            add(*recv, *arg);
                        }
                    }
                    PendingBuiltinOp::ContainerCallback {
                        recv,
                        cb: Some(cb),
                        this_arg,
                        ..
                    } if builtin_matched[idx] => {
                        add(*cb, *recv);
                        if let Some(arg) = this_arg {
                            add(*cb, *arg);
                        }
                    }
                    PendingBuiltinOp::ArrayReduce {
                        recv,
                        cb: Some(cb),
                        acc,
                        ..
                    } if builtin_matched[idx] => {
                        add(*cb, *recv);
                        add(*cb, *acc);
                    }
                    _ => {}
                }
            }
        });
        let mut flows: Vec<_> = escape_roots.into_iter().map(Flow::Exposed).collect();
        let mut exposed_values = NodeSet::new(n_nodes);
        let mut exposed_allocs = NodeSet::new(n_nodes);
        let mut supplied = NodeSet::new(n_nodes);
        while let Some(flow) = flows.pop() {
            match flow {
                Flow::Exposed(value) if exposed_values.insert(value) => {
                    for &alloc in &self.pts.values(value) {
                        if !exposed_allocs.insert(alloc) {
                            continue;
                        }
                        flows.extend(alloc_writes_map.neighbors(alloc).map(Flow::Exposed));
                        let target = self
                            .bound_user_fns
                            .get(&alloc)
                            .map_or(alloc, |b| b.target_fn);
                        if let Some(sig) = self.fn_sigs.get(&target) {
                            flows.push(Flow::Exposed(sig.ret));
                            flows.extend(sig.params.iter().copied().map(Flow::Supplied));
                            flows.extend(sig.rest_param.map(Flow::Supplied));
                            flows.extend(sig.arguments_node.map(Flow::Supplied));
                            flows.extend(sig.this_param.map(Flow::Supplied));
                        }
                        if let Some(class) = self.class_sigs.get(&alloc) {
                            flows.push(Flow::Exposed(class.instance_node));
                            flows.extend(class.ctor_params.iter().copied().map(Flow::Supplied));
                            flows.extend(class.ctor_rest.map(Flow::Supplied));
                            flows.extend(class.ctor_arguments.map(Flow::Supplied));
                        }
                    }
                }
                Flow::Supplied(input) if supplied.insert(input) => {
                    flows.extend(fwd_op.neighbors(input).map(Flow::Supplied));
                    flows.extend(exposures_by_input.neighbors(input).map(Flow::Exposed));
                }
                _ => {}
            }
        }
        (exposed_values, unbounded)
    }
}
