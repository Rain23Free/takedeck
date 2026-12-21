//! Puts the OMT libraries (MIT licence) next to takedeck.exe.

fn main() {
    println!("cargo:rerun-if-changed=vendor/omt");
    let Ok(out) = std::env::var("OUT_DIR") else { return };
    // OUT_DIR = target/<profile>/build/takedeck[-…]/…/out → target/<profile>
    let Some(target) = std::path::Path::new(&out)
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(|b| b.parent())
    else {
        return;
    };
    for f in ["libomt.dll", "libvmx.dll"] {
        let src = std::path::Path::new("vendor/omt").join(f);
        if src.exists() {
            let dst = target.join(f);
            let same = std::fs::metadata(&dst).ok().map(|m| m.len()) == std::fs::metadata(&src).ok().map(|m| m.len());
            if !same {
                let _ = std::fs::copy(&src, &dst);
            }
        }
    }
}
