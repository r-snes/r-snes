//! Proc macro crate which implements the DSL used
//! to implement the R-SNES CPU

mod helpers;
mod parser;

use parser::{Cycle, Instr, InstrBody, VarWidth};

use proc_macro2::{Ident, Span, TokenStream};
use quote::{ToTokens, format_ident, quote};

use crate::helpers::ModulePath;

fn gen_cycle_functions(
    name: &Ident,
    instr_body: InstrBody,
    module_path: ModulePath,
) -> TokenStream {
    let cycles = &instr_body.cycles;
    let post_instr = &instr_body.post_instr;
    let next_fetch = (!post_instr.is_empty()).then_some(format_ident!("{name}_fetch_next"));
    let module_path_str = module_path.to_string().replace("::", "_");

    let fn_ident = |i| {
        if i > cycles.len() {
            panic!("tried to generate fn_ident {i} (>{}) for {name}", cycles.len())
        }
        if i < cycles.len() {
            Some(format_ident!("{name}_cyc{}", i + 1))
        } else {
            next_fetch.clone()
        }
    };
    let name_cycle = |i| {
        match fn_ident(i) {
            Some(id) => {
                let variant = format_ident!("{module_path_str}_{id}");
                quote!(CpuCycle::#variant)
            }
            None => {
                quote!(cpu.next_fetch)
            }
        }
    };

    let mut ret = cycles
        .iter()
        .enumerate()
        .map(|(i, cyc)| {
            let func_name = fn_ident(i).unwrap();
            let next_cycle = name_cycle(i + 1);

            let (body, cyc_type) = match cyc {
                Cycle::Unconditional { body, cyc_type } => (body, cyc_type),
                Cycle::ConditionalIdle { body, condition } => (
                    &quote! {
                        #body
                        if !(#condition) {
                            return #next_cycle.cycle(cpu, _metalang_private_irqb);
                        }
                    },
                    &quote!(Internal),
                ),
            };

            let ret = quote! {
                register_cpu_cycle!(#module_path::#func_name);
                pub(crate) fn #func_name(cpu: &mut CPU, _metalang_private_irqb: bool) -> (CycleResult, CpuCycle) {
                    #body

                    (#cyc_type, #next_cycle)
                }
            };
            ret
        })
        .collect::<TokenStream>();

    if let Some(next_fetch) = next_fetch.as_ref() {
        ret.extend(quote! {
            register_cpu_cycle!(#module_path::#next_fetch);
            pub(crate) fn #next_fetch(cpu: &mut CPU, _metalang_private_irqb: bool) -> (CycleResult, CpuCycle) {
                #post_instr

                cpu.next_fetch.cycle(cpu, _metalang_private_irqb)
            }
        });
    }
    ret
}

/// Function that actually implements all the logic for the proc macro,
/// using the types provided by the `proc_macro2` crate, which have the
/// advantage of also existing outside of proc macro crates; and therefore
/// have more utilities built around them, which makes unit-testing easier,
/// among many other things.
pub(crate) fn cpu_instr2(input: TokenStream, inc_pc: bool) -> TokenStream {
    let Instr {
        name,
        module_path,
        body,
    } = match parser::Instr::parse(input, inc_pc) {
        Ok(instr) => instr,
        Err(msg) => panic!("{}", msg),
    };
    let mod_path_lit = module_path.to_str_literal();

    let cycle_funcs = match body {
        VarWidth::ConstWidth(instr_body) => gen_cycle_functions(&name, instr_body, module_path),
        VarWidth::VarWidth { short, long, data } => {
            let mut mod_path8 = module_path.clone();
            let mut mod_path16 = module_path.clone();

            mod_path8.segments.push(Ident::new("_8", Span::call_site()));
            mod_path16.segments.push(Ident::new("_16", Span::call_site()));

            let cyc_funcs8 = gen_cycle_functions(&name, short, mod_path8);
            let cyc_funcs16 = gen_cycle_functions(&name, long, mod_path16);
            let condition = data;

            let first_cyc_name = format_ident!("{}_cyc1", name);

            quote! {
                register_cpu_cycle!(#module_path::#first_cyc_name);
                pub(crate) fn #first_cyc_name(cpu: &mut CPU, irqb: bool) -> (CycleResult, CpuCycle) {
                    if #condition {
                        self::_16::#first_cyc_name(cpu, irqb)
                    } else {
                        self::_8::#first_cyc_name(cpu, irqb)
                    }
                }

                pub(crate) mod _8 {
                    use super::*;
                    use crate::instrs::prelude::*;

                    #cyc_funcs8
                }
                pub(crate) mod _16 {
                    use super::*;
                    use crate::instrs::prelude::*;

                    #cyc_funcs16
                }
            }
        }
    };

    // wrap the generated instruction in a submodule for it to be easier
    // to expand using cargo_expand
    quote! {
        pub(crate) use #name::*;
        pub(crate) mod #name {
            const _: () = assert!(module_path!().eq_ignore_ascii_case(#mod_path_lit));
            use super::*;
            use crate::instrs::prelude::*;

            #cycle_funcs
        }
    }
}

/// Explicitly registers a CPU cycle function to be included in the CPU cycle registry
#[proc_macro]
pub fn register_cpu_cycle(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    use proc_macro2::TokenStream;
    use std::fs::OpenOptions;
    use std::io::{Seek, SeekFrom, Read, Write};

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
            .write_all(format!("Self::{variant_name} => {module_path}(cpu, irqb),\n}}\n}}\n}}\n").as_bytes())
        .expect("write");
    }

    Default::default()
}

/// The main proc macro of this crate.
///
/// Syntax:
/// ```rs
/// cpu_instr!(instr_name {
///     instruction_body();
/// });
/// ```
///
/// This macro can be called at the top level (not necessarily within a
/// function body) since it will only produce function definitions.
///
/// The instruction name (`instr_name` in the above example) will be used
/// as the base for the function name(s) that will be generated, in the
/// following format: `("{}_cyc{}", instr_name, cycnum)`, where `cycnum`
/// is the cycle number starting at 1.
///
/// The instruction body comes in curly braces after the instruction name.
/// The body accepts special syntax (*meta instructions*) as well as
/// function-body Rust code.  
/// Meta-instructions are a statement starting by a `meta` identifier,
/// followed by a meta-instruction name (usually in all uppercase),
/// followed by operands and then a semicolon.
///
/// The most fundamental meta-instruction is `END_CYCLE`,
/// which taks a cycle type as parameter, and act as a cycle delimiter;
/// resulting in a separate function for each cycle.
///
/// For a reference of the available meta-instructions
/// and their behaviour, see the (not yet done because the language is still
/// very much subject to change) meta language reference in the module
/// documentation.
#[proc_macro]
pub fn cpu_instr(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    cpu_instr2(input.into(), true).into()
}

/// Same as `cpu_instr` but disables all PC increments that would
/// automatically be generated in the instruction code
///
/// This is especially useful for instructions which assign a value to PC,
/// (e.g. jumps and returns) because the automatically-generated PC increments
/// would conflict with what the instruction is trying to do to set the PC.
#[proc_macro]
pub fn cpu_instr_no_inc_pc(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    cpu_instr2(input.into(), false).into()
}

#[cfg(test)]
mod test {
    use super::*;

    #[track_caller]
    fn assert_tokstream_eq(actual: TokenStream, expected: TokenStream) {
        let Ok(actual) = syn::parse2::<syn::File>(actual) else {
            panic!("assert_tokstream_eq: actual doesn't parse");
        };
        let Ok(expected) = syn::parse2::<syn::File>(expected) else {
            panic!("assert_tokstream_eq: expected doesn't parse");
        };

        assert_eq!(
            actual,
            expected,
            "\n=====\nActual:\n{}\n=====\nExpected:\n{}\n",
            prettyplease::unparse(&actual),
            prettyplease::unparse(&expected)
        )
    }

    #[track_caller]
    fn assert_macro_produces(macro_input: TokenStream, exp_output: TokenStream) {
        assert_tokstream_eq(cpu_instr2(macro_input, false), exp_output)
    }

    #[track_caller]
    fn assert_macro_incpc_produces(macro_input: TokenStream, exp_output: TokenStream) {
        assert_tokstream_eq(cpu_instr2(macro_input, true), exp_output)
    }

    #[test]
    #[rustfmt::skip]
    fn test_inx() {
        assert_macro_produces(
            quote!(instr_inx {
                cpu.registers.X = cpu.registers.X.wrapping_add(1);
                cpu.registers.P.Z = cpu.registers.X == 0;
                cpu.registers.P.N = cpu.registers.X > 0x7fff;

                meta END_CYCLE Internal;
            }),
            quote!(
                pub(crate) use instr_inx::*;
                pub(crate) mod instr_inx {
                    use super::*;
                    use crate::instrs::prelude::*;

                    pub(crate) fn instr_inx_cyc1(
                        cpu: &mut CPU,
                        _metalang_private_irqb: bool
                    ) -> (CycleResult, InstrCycle) {
                        cpu.last_cycle(_metalang_private_irqb);
                        cpu.registers.X = cpu.registers.X.wrapping_add(1);
                        cpu.registers.P.Z = cpu.registers.X == 0;
                        cpu.registers.P.N = cpu.registers.X > 0x7fff;

                        (Internal, InstrCycle(cpu.next_fetch.0))
                    }
                }
            ),
        );
    }

    #[test]
    #[rustfmt::skip]
    fn test_some_instr() {
        assert_macro_produces(
            quote!(some_instr {
                some_function1(cpu);
                meta END_CYCLE Internal;

                some_function2(cpu);
                meta END_CYCLE Read;

                some_function3(cpu);
                meta END_CYCLE Write;
            }),
            quote!(
                pub(crate) use some_instr::*;
                pub(crate) mod some_instr {
                    use super::*;
                    use crate::instrs::prelude::*;

                    pub(crate) fn some_instr_cyc1(
                        cpu: &mut CPU,
                        _metalang_private_irqb: bool
                    ) -> (CycleResult, InstrCycle) {
                        some_function1(cpu);

                        (Internal, InstrCycle(some_instr_cyc2))
                    }
                    pub(crate) fn some_instr_cyc2(
                        cpu: &mut CPU,
                        _metalang_private_irqb: bool
                    ) -> (CycleResult, InstrCycle) {
                        some_function2(cpu);

                        (Read, InstrCycle(some_instr_cyc3))
                    }
                    pub(crate) fn some_instr_cyc3(
                        cpu: &mut CPU,
                        _metalang_private_irqb: bool
                    ) -> (CycleResult, InstrCycle) {
                        cpu.last_cycle(_metalang_private_irqb);
                        some_function3(cpu);

                        (Write, InstrCycle(cpu.next_fetch.0))
                    }
                }
            ),
        );
    }

    #[test]
    #[rustfmt::skip]
    fn conditional_cycle_type() {
        assert_macro_produces(
            quote!(test_instr {
                meta END_CYCLE if 1 == 0 { Internal } else { Read };

                meta END_CYCLE some_func_which_determines_cyc_type();
            }),
            quote! {
                pub(crate) use test_instr::*;
                pub(crate) mod test_instr {
                    use super::*;
                    use crate::instrs::prelude::*;

                    pub(crate) fn test_instr_cyc1(cpu: &mut CPU, _metalang_private_irqb: bool) -> (CycleResult, InstrCycle) {
                        (
                            if 1 == 0 { Internal } else { Read },
                            InstrCycle(test_instr_cyc2)
                        )
                    }

                    pub(crate) fn test_instr_cyc2(cpu: &mut CPU, _metalang_private_irqb: bool) -> (CycleResult, InstrCycle) {
                        cpu.last_cycle(_metalang_private_irqb);
                        (
                            some_func_which_determines_cyc_type(),
                            InstrCycle(cpu.next_fetch.0)
                        )
                    }
                }
            },
        );
    }

    #[test]
    #[rustfmt::skip]
    fn post_cycle_code() {
        assert_macro_produces(
            quote!(test_instr {
                meta END_CYCLE Read;

                cpu.registers.X = cpu.data_bus as u16;
            }),
            quote!(
                pub(crate) use test_instr::*;
                pub(crate) mod test_instr {
                    use super::*;
                    use crate::instrs::prelude::*;

                    pub(crate) fn test_instr_cyc1(cpu: &mut CPU, _metalang_private_irqb: bool) -> (CycleResult, InstrCycle) {
                        cpu.last_cycle(_metalang_private_irqb);
                        (
                            Read,
                            InstrCycle(|cpu, _metalang_private_irqb| {
                                cpu.registers.X = cpu.data_bus as u16;

                                (cpu.next_fetch.0)(cpu, _metalang_private_irqb)
                            })
                        )
                    }
                }
            ),
        );
    }

    #[test]
    #[rustfmt::skip]
    fn auto_inc_pc() {
        assert_macro_incpc_produces(
            quote!(test_instr {
                call_func1();
                meta END_CYCLE Internal;

                call_func2();
                meta END_CYCLE Internal;
            }),
            quote!(
                pub(crate) use test_instr::*;
                pub(crate) mod test_instr {
                    use super::*;
                    use crate::instrs::prelude::*;

                    pub(crate) fn test_instr_cyc1(
                        cpu: &mut CPU,
                        _metalang_private_irqb: bool
                    ) -> (CycleResult, InstrCycle) {
                        call_func1();

                        (Internal, InstrCycle(test_instr_cyc2))
                    }
                    pub(crate) fn test_instr_cyc2(
                        cpu: &mut CPU,
                        _metalang_private_irqb: bool
                    ) -> (CycleResult, InstrCycle) {
                        cpu.last_cycle(_metalang_private_irqb);
                        call_func2();

                        cpu.registers.PC = cpu.registers.PC.wrapping_add(1u16);
                        (Internal, InstrCycle(cpu.next_fetch.0))
                    }
                }
            ),
        );
    }

    #[test]
    #[rustfmt::skip]
    fn conditional_cycle() {
        assert_macro_produces(
            quote!(cond {
                let a = 0;
                meta IDLE_IF some_var < 0;
                meta END_CYCLE Internal;
            }),
            quote!(
                pub(crate) use cond::*;
                pub(crate) mod cond {
                    use super::*;
                    use crate::instrs::prelude::*;

                    pub(crate) fn cond_cyc1(
                        cpu: &mut CPU,
                        _metalang_private_irqb: bool
                    ) -> (CycleResult, InstrCycle) {
                        let a = 0;

                        if !(some_var < 0) {
                            return (cond_cyc2)(cpu, _metalang_private_irqb);
                        }
                        (Internal, InstrCycle(cond_cyc2))
                    }

                    pub(crate) fn cond_cyc2(
                        cpu: &mut CPU,
                        _metalang_private_irqb: bool
                    ) -> (CycleResult, InstrCycle) {
                        cpu.last_cycle(_metalang_private_irqb);
                        (Internal, InstrCycle(cpu.next_fetch.0))
                    }
                }
            ),
        )
    }

    #[test]
    #[rustfmt::skip]
    fn variable_width() {
        assert_macro_produces(
            quote!(varwidth {
                meta SET_OP_SIZE AccMem;
                meta SET_ADDRMODE_IMM;
                meta FETCH_OP_INTO cpu.internal_data_bus;
            }),
            quote!(
                pub(crate) use varwidth::*;
                pub(crate) mod varwidth {
                    use super::*;
                    use crate::instrs::prelude::*;

                    pub(crate) fn varwidth_cyc1(cpu: &mut CPU, irqb: bool) -> (CycleResult, InstrCycle) {
                        if !cpu.registers.E && !cpu.registers.P.M {
                            self::_16::varwidth_cyc1(cpu, irqb)
                        } else {
                            self::_8::varwidth_cyc1(cpu, irqb)
                        }
                    }

                    pub(crate) mod _8 {
                        use super::*;
                        use crate::instrs::prelude::*;
                        pub(crate) fn varwidth_cyc1(cpu: &mut CPU, _metalang_private_irqb: bool) -> (CycleResult, InstrCycle) {
                            cpu.last_cycle(_metalang_private_irqb);
                            cpu.addr_bus.addr = cpu.addr_bus.addr.wrapping_add(1u16);
                            (
                                Read,
                                InstrCycle(|cpu, _metalang_private_irqb| {
                                    *cpu.internal_data_bus.lo_mut() = cpu.data_bus;
                                    (cpu.next_fetch.0)(cpu, _metalang_private_irqb)
                                })
                            )
                        }
                    }

                    pub(crate) mod _16 {
                        use super::*;
                        use crate::instrs::prelude::*;
                        pub(crate) fn varwidth_cyc1(cpu: &mut CPU, _metalang_private_irqb: bool) -> (CycleResult, InstrCycle) {
                            cpu.addr_bus.addr = cpu.addr_bus.addr.wrapping_add(1u16);
                            (Read, InstrCycle(varwidth_cyc2))
                        }

                        pub(crate) fn varwidth_cyc2(cpu: &mut CPU, _metalang_private_irqb: bool) -> (CycleResult, InstrCycle) {
                            cpu.last_cycle(_metalang_private_irqb);
                            *cpu.internal_data_bus.lo_mut() = cpu.data_bus;
                            cpu.addr_bus.addr = cpu.addr_bus.addr.wrapping_add(1);

                            (
                                Read,
                                InstrCycle(|cpu, _metalang_private_irqb| {
                                    *cpu.internal_data_bus.hi_mut() = cpu.data_bus;
                                    (cpu.next_fetch.0)(cpu, _metalang_private_irqb)
                                })
                            )
                        }
                    }
                }
            ),
        )
    }
}
