//! Embeds the kernel named by GOS_KERNEL_ELF, if any, for a one-file launcher.

fn main() {
    println!("cargo::rerun-if-env-changed=GOS_KERNEL_ELF");
    println!("cargo::rerun-if-changed=build.rs");
    let source = match std::env::var("GOS_KERNEL_ELF") {
        Ok(path) if !path.is_empty() => {
            let path = std::fs::canonicalize(&path)
                .unwrap_or_else(|e| panic!("GOS_KERNEL_ELF={path}: {e}"));
            println!("cargo::rerun-if-changed={}", path.display());
            format!("Some(include_bytes!({:?}))", path.display().to_string())
        }
        _ => "None".into(),
    };
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("embedded_kernel.rs");
    std::fs::write(out, source).unwrap();
}
