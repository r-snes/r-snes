
use proc_macro2::TokenStream;
use quote::format_ident;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};

use crate::ModulePath;

pub fn register_cpu_cycle2(input: TokenStream) {
    let input: TokenStream = input.into();

    let mut it = input.into_iter();
    let (mut module_path, _next) = ModulePath::from_tokens(&mut it).unwrap();

    let module_path_str = module_path.to_string();
    let variant_name = module_path_str.replace("::", "_");

    {
        let mut enum_file = OpenOptions::new()
            .write(true)
            .read(true)
            .open(std::env::var("CPU_CYCLE_ENUM_FILE").unwrap())
            .expect("open");

        let mut contents = String::new();
        enum_file.read_to_string(&mut contents).unwrap();
        if contents.contains(&format!("\n{variant_name},")) {
            return Default::default();
        }

        enum_file.lock().expect("lock");
        enum_file.seek(SeekFrom::End(-2)).expect("seek");

        enum_file
            .write_all(format!("{variant_name},\n}}\n").as_bytes())
            .expect("write");
    }
    module_path.segments[0] = format_ident!("crate");
    {
        let mut impl_file = OpenOptions::new()
            .write(true)
            .open(std::env::var("CPU_CYCLE_IMPL_FILE").unwrap())
            .expect("open");

        impl_file.lock().expect("lock");
        impl_file.seek(SeekFrom::End(-6)).expect("seek");

        impl_file
            .write_all(
                format!("Self::{variant_name} => {module_path}(cpu, irqb),\n}}\n}}\n}}\n")
                    .as_bytes(),
            )
            .expect("write");
    }

    Default::default()
}
