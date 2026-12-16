// Embeds the Windows application icon.
//
// Note: `gpui-pre` (linked transitively via `gpui-kit`) embeds its own default
// RT_MANIFEST (#1) via `embed-resource`; adding a second RT_MANIFEST here triggers
// MSVC CVT1100. For elevated release packaging, `scripts/build-release.ps1` applies
// `crates/corepilot-ui/corepilot.manifest` (requireAdministrator + permonitorv2)
// post-link via Windows SDK `mt.exe -manifest ... -outputresource:corepilot.exe;#1`.
fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=../../icons/icon.ico");
        let mut res = winres::WindowsResource::new();
        res.set_icon("../../icons/icon.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winres compile skipped: {e}");
        }
    }
}
