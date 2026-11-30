//! Build script used to generate an enum with 1 variant per CPU cycle function

fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let file = format!("{out}/cpu_cycle_enum.rs");

    std::fs::write(&file, "enum CpuCycle {\n}\n").unwrap();
    println!("cargo::rustc-env=CPU_CYCLE_ENUM_FILE={file}");

    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=instr_metalang_procmacro")
}
