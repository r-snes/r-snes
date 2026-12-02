#[path = "../../src/lib.rs"]
mod parent;
pub(crate) use parent::*; // for `crate::` imports to work inside `parent`

include!(env!("IMPORT_MACROS_FILE"));
