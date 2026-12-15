use anyhow::Result;

pub fn run(_args: Vec<String>) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(lampas_launcher_core::facade::bench::run_all_benchmarks())
}
