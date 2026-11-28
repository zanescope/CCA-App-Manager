#[path = "../tests/support/ipc_contract.rs"]
mod ipc_contract;

fn main() -> std::io::Result<()> {
    std::fs::write(ipc_contract::output_path(), ipc_contract::generated())
}
