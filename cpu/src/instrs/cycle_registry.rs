cfg_select! {
    feature = "cycle_enum_use" => {
        ::cycle_registry::include_cycle_enum!();
        ::cycle_registry::include_cycle_impl!();
    },
    _ => {
        pub enum CpuCycle {}
    }
}
