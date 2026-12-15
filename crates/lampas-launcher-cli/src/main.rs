mod cmd_bench;
mod cmd_config_patch;
mod cmd_platform_win;

use anyhow::Result;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("config-patch") => cmd_config_patch::run(args.collect()),
        Some("platform-win") => cmd_platform_win::run(args.collect()),
        Some("bench") => cmd_bench::run(args.collect()),
        Some(other) => {
            anyhow::bail!(
                "unknown subcommand '{other}'; expected 'config-patch', 'platform-win', or 'bench'"
            );
        }
        None => {
            println!("lampas-launcher-cli: use 'config-patch', 'platform-win', or 'bench'");
            Ok(())
        }
    }
}
