# Agent guidelines: lampas-launcher

Rust + GPUI desktop launcher for Lampas SMP (`gpui` / `gpui_platform` pinned by commit SHA to `zed-industries/gpui` with upstream Linux `[patch.crates-io]` overrides).

## Workspace layout

- `Cargo.toml` — workspace root and `[workspace.package] version` (single source of truth for launcher version, mirrored by `LAUNCHER_VERSION` in `crates/lampas-launcher-core/src/types.rs`).
- `crates/lampas-launcher-core/` — core library (`policy_config`, `auth_services`, `sync_storage`, `config_patch`, `mc_runtime`, `platform_win`, `facade`, `types`).
- `crates/lampas-launcher-gpui/` — GPUI `0.3.0` desktop UI (`views/`, `widgets/`, `backend_bridge.rs`, `tray.rs`, `fonts.rs`, `theme.rs`).
- `crates/lampas-launcher-cli/` — CLI runner for benchmarks, config-patch parity, and Windows platform checks.
- `packaging/` — Windows NSIS (`installer.nsi`) and MSIX (`msix/AppxManifest.prod.xml`) definitions.
- `scripts/` — portable packaging and security-artifact scripts (`package-win.ps1`, `package-msix.ps1`, `package-linux.sh`, `security-artifacts.py`).
- `assets/` — launcher icons and bundled fonts (`assets/fonts/`).

## Review checklist

- Run `cargo fmt --all -- --check` before finishing.
- Run `cargo clippy --workspace --all-targets --locked -- -D warnings`.
- Run `cargo test --workspace --locked`.
- Run `cargo build --release --locked -p lampas-launcher-gpui` when changing UI, packaging, or platform code.
- Write all text files with UTF-8 (no BOM) and LF (`\n`) line endings.
- Use conventional commits for commit messages.

## Lampas knowledgebase (lampas-kb)

`.mcp.json` connects the `lampas-kb` MCP server at `https://kb.lampas.town/mcp`; it needs a token from https://kb.lampas.town/auth/token in the `LAMPAS_KB_TOKEN` environment variable ([kb README](https://github.com/justbecauseph/lampas-two-kb/blob/main/kb/README.md#mcp-server-lampas-kb)). Ask it before stating what is deployed, decided or designed for Lampas 2 outside this repository: take versions from its `status` tool, attribute discussion to the person who said it, and treat plans as intent.
