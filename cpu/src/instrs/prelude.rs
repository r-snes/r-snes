//! Module which contains basic imports needed by all
//! files which implement instructions.
//!
//! Should be imported as `use some::path::to::prelude::*;` to automatically
//! import everything required.

pub(crate) use crate::cpu::{CPU, CycleResult, CycleResult::*};
#[cfg(feature = "cycle_enum_use")]
pub(crate) use crate::instrs::instr_tab::opcode_fetch;
#[cfg(feature = "cycle_enum_use")]
pub(crate) use crate::instrs::cycle_registry::CpuCycle;
pub(crate) use instr_metalang_procmacro::register_cpu_cycle;
pub(crate) use common::snes_address::{SnesAddress, snes_addr};
pub(crate) use common::u16_split::*;
