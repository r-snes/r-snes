//! Build script used to generate an enum with 1 variant per CPU cycle function

const ENUM_FILE_TEMPLATE: &str = "#[expect(non_camel_case_types, missing_docs)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum CpuCycle {
}
";

const IMPL_FILE_TEMPLATE: &str = "impl CpuCycle {
pub fn cycle(self, cpu: &mut crate::cpu::CPU, irqb: bool) -> (crate::cpu::CycleResult, CpuCycle) {
match self {
}
}
}
";

fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let enum_file = format!("{out}/cpu_cycle_enum.rs.in");
    let impl_file = format!("{out}/cpu_cycle_impl.rs.in");
    let import_macros_file = format!("{out}/import_macros.rs.in");

    std::fs::write(&enum_file, ENUM_FILE_TEMPLATE).unwrap();
    println!("cargo::rustc-env=CPU_CYCLE_ENUM_FILE={enum_file}");

    std::fs::write(&impl_file, IMPL_FILE_TEMPLATE).unwrap();
    println!("cargo::rustc-env=CPU_CYCLE_IMPL_FILE={impl_file}");

    let import_macros = format!(r#"
    #[macro_export]
    /// Include the enum definition (expands to a call to `include!`)
    macro_rules! include_cycle_enum {{
        () => {{
            include!("{enum_file}");
        }}
    }}
    // /// Include the enum definition (expands to a call to `include!`)
    // pub use include_cycle_enum;

    #[macro_export]
    /// Include the impl definition (expands to a call to `include!`)
    macro_rules! include_cycle_impl {{
        () => {{
            include!("{impl_file}");
        }}
    }}
    // /// Include the impl definition (expands to a call to `include!`)
    // pub use include_cycle_impl;
    "#);
    std::fs::write(&import_macros_file, &import_macros).unwrap();
    println!("cargo::rustc-env=IMPORT_MACROS_FILE={import_macros_file}");

    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=../src");
    println!("cargo::rerun-if-changed=../instr_metalang_procmacro")
}
