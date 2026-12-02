/// Windows Common Controls v6 manifest (the same one tauri-build embeds by default).
const COMMON_CONTROLS_MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
</assembly>
"#;

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    // Unit-test binaries import `comctl32!TaskDialogIndirect` (dialog plugin) and exit with
    // STATUS_ENTRYPOINT_NOT_FOUND (0xc0000139) unless they carry the Common Controls v6 manifest,
    // but tauri-build links its resource file (which holds the manifest) into binaries only.
    if target_os == "windows" && target_env == "msvc" {
        // MSVC: let the linker embed the manifest into every linked target (app, CLI and tests),
        // as tauri-build documents for `new_without_app_manifest`. Linking tauri-build's
        // `resource.lib` into all targets instead would put a second copy of the same resources
        // into the binaries (CVT1100 duplicate resource).
        let windows = tauri_build::WindowsAttributes::new_without_app_manifest();
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows)).expect("failed to run tauri-build");
        let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        let manifest = out.join("velltex-common-controls.manifest");
        std::fs::write(&manifest, COMMON_CONTROLS_MANIFEST).expect("failed to write the Windows manifest");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
        return;
    }

    tauri_build::build();
    // GNU toolchain: tauri-build only emits `cargo:rustc-link-arg-bins` for the manifest resource
    // (`libresource.a`), so link it into the (debug) test targets as well.
    if target_os == "windows" && std::env::var("PROFILE").as_deref() != Ok("release") {
        if let Ok(out) = std::env::var("OUT_DIR") {
            for name in ["libresource.a", "resource.lib"] {
                let p = std::path::Path::new(&out).join(name);
                if p.is_file() {
                    println!("cargo:rustc-link-arg={}", p.display());
                    break;
                }
            }
        }
    }
}
