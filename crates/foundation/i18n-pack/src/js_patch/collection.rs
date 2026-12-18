//! Parse the next batch while the preceding one updates the graph. Only a
//! mutable borrow of the graph changes threads. Every Oxc AST stays on the
//! thread which owns its allocator, and each module is visited in input order.
use super::{
    parse_js_for_path, recycle_arena, Allocator, ArchiveJsModule, KeyTaintAnalyzer, ModuleScan,
};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

const BATCH_BYTES: usize = 192 * 1024;
const BATCH_FILES: usize = 64;
struct Batch<'a> {
    first: usize,
    modules: &'a mut [ArchiveJsModule],
    wait_for_previous: bool,
}

fn visit<'g>(
    batches: Vec<Batch<'_>>,
    scans: &[ModuleScan],
    failed: &[bool],
    take: Receiver<&'g mut KeyTaintAnalyzer>,
    give: SyncSender<&'g mut KeyTaintAnalyzer>,
) {
    let mut arena = Allocator::default();
    for Batch {
        first,
        modules,
        wait_for_previous,
    } in batches
    {
        // A large file can overlap a regular batch in either order.
        // Only consecutive oversized files need a barrier before parsing.
        let acquire = || take.recv().expect("graph worker stopped before handoff");
        let early = wait_for_previous.then(acquire);
        let programs: Vec<_> = modules
            .iter()
            .enumerate()
            .map(|(offset, module)| {
                if failed[first + offset] || module.source.is_empty() {
                    None
                } else {
                    Some(parse_js_for_path(
                        &arena,
                        &module.relative_path,
                        &module.source,
                    ))
                }
            })
            .collect();
        let graph = early.unwrap_or_else(acquire);
        for (offset, parsed) in programs.into_iter().enumerate() {
            if let Some(program) = parsed {
                graph.collect_program(first + offset, program.as_ref());
            }
        }
        recycle_arena(&mut arena);
        for (offset, module) in modules.iter_mut().enumerate() {
            if scans[first + offset].discard_source {
                module.source = String::new();
            }
        }
        // The last batch has no successor. A panicking worker disconnects
        // its channel too, so its peer cannot block the scoped join.
        if give.send(graph).is_err() {
            break;
        }
    }
}

impl KeyTaintAnalyzer {
    pub(super) fn pipeline(
        &mut self,
        mut modules: &mut [ArchiveJsModule],
        scans: &[ModuleScan],
    ) -> bool {
        let failed: Vec<_> = self.modules.iter().map(|m| m.parse_failed).collect();
        let mut lanes = [Vec::new(), Vec::new()];
        let mut first = 0;
        let mut lane = 0;
        let mut previous_large = false;
        while !modules.is_empty() {
            let mut bytes = 0;
            let mut count = 0;
            for m in modules.iter().take(BATCH_FILES) {
                bytes += m.source.len();
                if count != 0 && bytes > BATCH_BYTES {
                    break;
                }
                count += 1;
            }
            let (batch, remaining) = modules.split_at_mut(count);
            let large = batch[0].source.len() > BATCH_BYTES;
            lanes[lane].push(Batch {
                first,
                modules: batch,
                wait_for_previous: previous_large && large,
            });
            previous_large = large;
            modules = remaining;
            first += count;
            lane ^= 1;
        }
        let [even, odd] = lanes;
        if odd.is_empty() {
            return false;
        }
        std::thread::scope(|scope| {
            let (tx_even, rx_even) = sync_channel(1);
            let (tx_odd, rx_odd) = sync_channel(1);
            let failed = &failed[..];
            tx_even.send(self).expect("initial graph handoff");
            let worker = std::thread::Builder::new()
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || visit(odd, scans, failed, rx_odd, tx_even));
            let Ok(worker) = worker else {
                return false;
            };
            visit(even, scans, failed, rx_even, tx_odd);
            worker.join().expect("graph worker panicked");
            true
        })
    }
}
