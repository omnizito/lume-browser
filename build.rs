use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/lume.ico");
    println!("cargo:rerun-if-changed=windows/lume.manifest");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = fs::read("assets/lume.ico").expect("read application icon");
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..6].to_vec();
    let mut resources = Vec::new();
    write_resource(&mut resources, 0, 0, 0, &[]);
    let (entries, _) = ico[6..].as_chunks::<16>();
    for (index, entry) in (0..count).zip(entries) {
        let id = index + 1;
        let length = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        write_resource(&mut resources, 3, id, 0x1030, &ico[offset..offset + length]);
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    write_resource(&mut resources, 14, 1, 0x1030, &group);
    write_resource(
        &mut resources,
        24,
        1,
        0x1030,
        include_bytes!("windows/lume.manifest"),
    );
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("lume.res");
    fs::write(&output, resources).expect("write Windows icon resources");
    println!("cargo:rustc-link-arg-bin=Lume={}", output.display());
}

fn write_resource(output: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
    // A numeric type and name fit in the 32-byte Windows resource header.
    for value in [data.len() as u32, 32] {
        output.extend_from_slice(&value.to_le_bytes());
    }
    for value in [0xffff, kind, 0xffff, id] {
        output.extend_from_slice(&value.to_le_bytes());
    }
    output.extend_from_slice(&0u32.to_le_bytes());
    output.extend_from_slice(&flags.to_le_bytes());
    output.extend_from_slice(&[0; 10]);
    output.extend_from_slice(data);
    output.resize(output.len().next_multiple_of(4), 0);
}
