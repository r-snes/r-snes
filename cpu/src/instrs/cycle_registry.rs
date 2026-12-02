cfg_select! {
    // the enum exists
    feature = "cycle_enum_use" => {
        ::cycle_registry::include_cycle_enum!();
        ::cycle_registry::include_cycle_impl!();
    },
    _ => {
        #[derive(Copy, Clone)]
        pub enum CpuCycle {}
    }
}


