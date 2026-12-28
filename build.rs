//! Puts the OMT libraries (MIT licence) next to takedeck.exe and gives the program its symbol.

fn main() {
    println!("cargo:rerun-if-changed=vendor/omt");
    println!("cargo:rerun-if-changed=assets/takedeck.ico");
    let Ok(out) = std::env::var("OUT_DIR") else { return };
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc") {
        let res = std::path::Path::new(&out).join("takedeck.res");
        if let Some(b) = resources() {
            if std::fs::write(&res, b).is_ok() {
                println!("cargo:rustc-link-arg-bins={}", res.display());
            }
        }
    }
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

/// Symbol and version details in the form Microsoft's linker takes (.res).
fn resources() -> Option<Vec<u8>> {
    let ico = std::fs::read("assets/takedeck.ico").ok()?;
    let mut out = Vec::new();
    let mut add = |kind: u16, id: u16, data: &[u8]| {
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(32u32.to_le_bytes());
        for v in [0xFFFF, kind, 0xFFFF, id] {
            out.extend(v.to_le_bytes());
        }
        out.extend([0u8; 4]);
        out.extend([0x30, 0x10, 0x07, 0x04]); // flags, language: German
        out.extend([0u8; 8]);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    };
    // the empty entry every such file begins with
    add(0, 0, &[]);
    let word = |o: usize| u16::from_le_bytes([ico[o], ico[o + 1]]);
    let long = |o: usize| u32::from_le_bytes([ico[o], ico[o + 1], ico[o + 2], ico[o + 3]]) as usize;
    let mut group = ico[..6].to_vec();
    for k in 0..word(4) as usize {
        let e = 6 + k * 16;
        add(3, k as u16 + 1, &ico[long(e + 12)..long(e + 12) + long(e + 8)]);
        group.extend(&ico[e..e + 12]);
        group.extend((k as u16 + 1).to_le_bytes());
    }
    add(14, 1, &group);

    let version = std::env::var("CARGO_PKG_VERSION").ok()?;
    let n: Vec<u16> = version.split('.').filter_map(|p| p.parse().ok()).chain([0, 0, 0]).collect();
    // one block: length, length of the value, text?, name, value, inner blocks
    fn block(name: &str, value: &[u8], count: u16, text: u16, inner: &[Vec<u8>]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend([0, 0]);
        b.extend(count.to_le_bytes());
        b.extend(text.to_le_bytes());
        b.extend(name.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()));
        b.resize(b.len().next_multiple_of(4), 0);
        b.extend(value);
        for i in inner {
            b.resize(b.len().next_multiple_of(4), 0);
            b.extend(i);
        }
        let len = b.len() as u16;
        b[..2].copy_from_slice(&len.to_le_bytes());
        b
    }
    let line = |name: &str, text: &str| {
        let v: Vec<u8> = text.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect();
        block(name, &v, v.len() as u16 / 2, 1, &[])
    };
    let hi = ((n[0] as u32) << 16 | n[1] as u32).to_le_bytes();
    let lo = ((n[2] as u32) << 16).to_le_bytes();
    let mut fixed = Vec::new();
    fixed.extend(0xFEEF04BDu32.to_le_bytes());
    fixed.extend(0x10000u32.to_le_bytes());
    for v in [hi, lo, hi, lo] {
        fixed.extend(v);
    }
    for v in [0x3Fu32, 0, 0x40004, 1, 0, 0, 0] {
        fixed.extend(v.to_le_bytes());
    }
    let lines = [line("FileDescription", "TakeDeck"), line("ProductName", "TakeDeck"), line("FileVersion", &version), line("ProductVersion", &version)];
    let strings = block("StringFileInfo", &[], 0, 1, &[block("040704B0", &[], 0, 1, &lines)]);
    let vars = block("VarFileInfo", &[], 0, 1, &[block("Translation", &[0x07, 0x04, 0xB0, 0x04], 4, 0, &[])]);
    add(16, 1, &block("VS_VERSION_INFO", &fixed, 52, 0, &[strings, vars]));
    Some(out)
}
