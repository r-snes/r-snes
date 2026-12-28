//! Main module declaring the Plugin struct and related types

// uncomment below if code coverage is getting too low, as
// it would be "fine" to count GUI code towards coverage
// #[cfg(not(tarpaulin_include))]
pub mod gui;

use crate::perm_tree::{PermTreeNode, RSnesPermissions};
use crate::plugin::gui::PluginPermRequest;

use std::cell::Cell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use common::snes_address::SnesAddress;
use piccolo as picc;
use piccolo::io as p_io;
use std::fs;

/// Error type describing the various reasons why a
/// plugin might have failed to load.
#[derive(Debug)]
pub enum PluginLoadError {
    /// Error opening the file: either does not exist or isn't readable
    OpenError(std::io::Error),
    /// Error creating a buffered reader for the file
    BufCreationError(std::io::Error),
    /// Error when reading the file
    ReadError(std::io::Error),
    /// Error executing the file as lua (could be either that
    /// it's not valid lua, or a lua runtime error)
    LuaError(picc::error::ExternError),
    /// The value returned by the plugin file is not a valid plugin table
    PluginTabError(picc::error::ExternError),
    /// The code of the plugin file ran for longer than [`Plugin::MAX_RUN_TIME`]
    TimedOut,
}

/// Why a call to a plugin's lua code failed
#[derive(Debug)]
pub enum PluginRunError {
    /// The lua code raised an error
    Lua(picc::ExternError),
    /// The lua code ran for longer than [`Plugin::MAX_RUN_TIME`]
    TimedOut,
}

impl From<picc::ExternError> for PluginRunError {
    fn from(error: picc::ExternError) -> Self {
        Self::Lua(error)
    }
}

/// A Lua plugin which may be loaded in the R-SNES emulator
pub struct Plugin {
    /// The lua VM
    pub lua: picc::Lua,
    /// The path of the file if loaded from disk
    pub path: Option<PathBuf>,
    /// What the plugin file returned: perm requests, functions etc.
    pub table: PluginTable,

    /// Runtime scheduling cursor for `autoactions.on_interval`: the
    /// `master_cycles` value at which the next interval should fire.
    /// `None` until the first `update()` call lazily initializes it
    /// (we don't know the current `master_cycles` at load time).
    /// This is deliberately kept outside of `PluginTable` since it's
    /// mutable runtime state, not parsed plugin configuration.
    pub next_interval_master_cycle: Option<u64>,
    /// Runtime scheduling cursor for `autoactions.on_real_interval`: the
    /// wall-clock instant at which the next real-time interval should
    /// fire. Like `next_interval_master_cycle`, it is `None` until the
    /// first `update()` call initializes it, and it is mutable runtime
    /// state rather than parsed plugin configuration.
    pub next_real_interval_instant: Option<std::time::Instant>,
    /// Wall-clock reference point for `autoactions.on_real_interval`: the
    /// instant real-time scheduling started. The elapsed real time passed
    /// to `run_on_real_interval` is measured from here, the way the
    /// emulated-time interval counts from `master_cycles == 0`. `None`
    /// until the first `update()` call sets it.
    pub real_interval_origin: Option<std::time::Instant>,

    /// Controller buttons the plugin is pressing (JOY1 layout), to release
    /// them when it is unloaded. Shared with the lua input functions.
    pub held_buttons: Rc<Cell<u16>>,
}

/// The data described in the lua table returned by
/// the plugin file
#[derive(Debug, Default)]
pub struct PluginTable {
    /// Permissions requested by the plugin
    pub perms: RSnesPermissions,

    /// Actions which can be run manually by the user
    pub actions: PluginActions,

    /// Actions which are run automatically on certain events
    pub autoactions: PluginAutoActions,

    /// The lua function that will be run when the plugin is successfully
    /// loaded, right after the user accepted the permission request
    pub init: Option<picc::StashedClosure>,

    /// The lua function that will be run when the plugin is
    /// unloaded from the emulator
    pub exit: Option<picc::StashedClosure>,
}

/// The plugin "actions" (lua functions) which can be manually
/// triggered by the user
///
/// (for now we only accept a single action)
#[derive(Debug, Default)]
pub struct PluginActions {
    /// The "default" action of the plugin, which can be called manually
    /// by the user as many times as they want
    pub default: Option<picc::StashedClosure>,
}

/// An action to run at a set interval
#[derive(Debug)]
pub struct IntervalAction {
    /// Interval to wait between calls
    pub interval_seconds: f64,
    /// Function to run
    pub action: picc::StashedClosure,
}

/// Plugin "autoactions" (lua functions) which are to be run
/// automatically on certain events
#[derive(Debug, Default)]
pub struct PluginAutoActions {
    /// Closure stored to run on each CPU cycle
    pub on_instr: Option<picc::StashedClosure>,

    /// Fires at a fixed interval of *emulated* time (see [`IntervalAction`]).
    /// Scales with emulation speed and pauses when emulation pauses,
    /// since it's driven by `master_cycles`.
    pub on_interval: Option<IntervalAction>,

    /// Fires at a fixed interval of *real* (wall-clock) time. Runs on
    /// its own schedule regardless of emulation speed or pause state.
    /// Shares [`IntervalAction`]'s shape (`{ seconds, action }`) since
    /// the lua-facing config is identical -- only how the interval is
    /// measured differs, which is a `rsnes.rs`-side concern.
    pub on_real_interval: Option<IntervalAction>,
}

impl<'gc> picc::FromValue<'gc> for PluginTable {
    fn from_value(
        ctx: picc::Context<'gc>,
        value: picc::Value<'gc>,
    ) -> Result<Self, picc::TypeError> {
        use picc::*;

        let picc::Value::Table(tab) = value else {
            return Err(picc::TypeError {
                expected: "table",
                found: value.type_name(),
            });
        };

        let mut ret = Self::default();

        for (key, value) in tab {
            let Value::String(key) = key else {
                eprintln!("found unexpected non-string key [{}]", key.display());
                continue;
            };

            match key.as_bytes() {
                b"init" => {
                    ret.init = match value {
                        Value::Function(Function::Closure(c)) => Some(ctx.stash(c)),
                        v => {
                            return Err(picc::TypeError {
                                expected: "init function or nil",
                                found: v.type_name(),
                            });
                        }
                    }
                }
                b"exit" => {
                    ret.exit = match value {
                        Value::Function(Function::Closure(c)) => Some(ctx.stash(c)),
                        v => {
                            return Err(picc::TypeError {
                                expected: "exit function or nil",
                                found: v.type_name(),
                            });
                        }
                    }
                }
                b"permissions" => {
                    ret.perms = RSnesPermissions::from_lua(ctx, value).ok_or(picc::TypeError {
                        expected: "permission table",
                        found: "nil",
                    })?
                }

                b"actions" => ret.actions = FromValue::from_value(ctx, value)?,
                b"autoactions" => ret.autoactions = FromValue::from_value(ctx, value)?,

                _ => eprintln!(
                    "found unknow key in plugin table: [{:?}]",
                    key.debug_lossy()
                ),
            }
        }

        Ok(ret)
    }
}

impl<'gc> picc::FromValue<'gc> for PluginActions {
    fn from_value(
        ctx: picc::Context<'gc>,
        value: picc::Value<'gc>,
    ) -> Result<Self, picc::TypeError> {
        use picc::*;

        let picc::Value::Table(tab) = value else {
            return Err(picc::TypeError {
                expected: "table",
                found: value.type_name(),
            });
        };

        let mut ret = Self::default();

        for (key, value) in tab {
            let Value::String(key) = key else {
                eprintln!("found unexpected non-string key [{}]", key.display());
                continue;
            };

            match key.as_bytes() {
                b"default" => {
                    ret.default = match value {
                        Value::Function(Function::Closure(c)) => Some(ctx.stash(c)),
                        v => {
                            return Err(picc::TypeError {
                                expected: "default function or nil",
                                found: v.type_name(),
                            });
                        }
                    }
                }
                _ => eprintln!(
                    "found unknow key in plugin table: [{:?}]",
                    key.debug_lossy()
                ),
            }
        }

        Ok(ret)
    }
}

impl<'gc> picc::FromValue<'gc> for PluginAutoActions {
    fn from_value(
        ctx: picc::Context<'gc>,
        value: picc::Value<'gc>,
    ) -> Result<Self, picc::TypeError> {
        use picc::*;

        let picc::Value::Table(tab) = value else {
            return Err(picc::TypeError {
                expected: "table",
                found: value.type_name(),
            });
        };

        let mut ret = Self::default();

        for (key, value) in tab {
            let Value::String(key) = key else {
                eprintln!("found unexpected non-string key [{}]", key.display());
                continue;
            };

            match key.as_bytes() {
                b"on_instr" => {
                    ret.on_instr = match value {
                        Value::Function(Function::Closure(c)) => Some(ctx.stash(c)),
                        v => {
                            return Err(picc::TypeError {
                                expected: "on_instr function or nil",
                                found: v.type_name(),
                            });
                        }
                    }
                }
                b"on_interval" => {
                    ret.on_interval = Some(IntervalAction::from_value(ctx, value)?);
                }
                b"on_real_interval" => {
                    ret.on_real_interval = Some(IntervalAction::from_value(ctx, value)?);
                }
                _ => eprintln!(
                    "found unknow key in plugin table: [{:?}]",
                    key.debug_lossy()
                ),
            }
        }

        Ok(ret)
    }
}

impl<'gc> picc::FromValue<'gc> for IntervalAction {
    fn from_value(
        ctx: picc::Context<'gc>,
        value: picc::Value<'gc>,
    ) -> Result<Self, picc::TypeError> {
        use picc::*;

        let Value::Table(tab) = value else {
            return Err(picc::TypeError {
                expected: "on_interval table ({ seconds = <number>, action = <function> })",
                found: value.type_name(),
            });
        };

        let mut interval_seconds = None;
        let mut action = None;

        for (key, value) in tab {
            let Value::String(key) = key else {
                eprintln!("found unexpected non-string key [{}]", key.display());
                continue;
            };

            match key.as_bytes() {
                b"seconds" => {
                    interval_seconds = match value {
                        Value::Integer(i) => Some(i as f64),
                        Value::Number(n) => Some(n),
                        v => {
                            return Err(picc::TypeError {
                                expected: "seconds: number",
                                found: v.type_name(),
                            });
                        }
                    };
                }
                b"action" => {
                    action = match value {
                        Value::Function(Function::Closure(c)) => Some(ctx.stash(c)),
                        v => {
                            return Err(picc::TypeError {
                                expected: "action: function",
                                found: v.type_name(),
                            });
                        }
                    };
                }
                _ => eprintln!(
                    "found unknow key in on_interval table: [{:?}]",
                    key.debug_lossy()
                ),
            }
        }

        Ok(Self {
            interval_seconds: interval_seconds.ok_or(picc::TypeError {
                expected: "seconds field",
                found: "nil",
            })?,
            action: action.ok_or(picc::TypeError {
                expected: "action field",
                found: "nil",
            })?,
        })
    }
}

impl Plugin {
    /// How long a single call to lua code may run.
    #[cfg(not(test))]
    pub const MAX_RUN_TIME: Duration = Duration::from_secs(5);
    /// Shorter in the unit tests to avoid slowing down the test suite too much
    #[cfg(test)]
    pub const MAX_RUN_TIME: Duration = Duration::from_millis(100);

    /// Loads a plugin from the file passed as parameter
    pub fn load_from_file(path: &Path) -> Result<Self, PluginLoadError> {
        let file = fs::File::open(path).map_err(PluginLoadError::OpenError)?;
        let mut file = p_io::buffered_read(file).map_err(PluginLoadError::BufCreationError)?;
        let mut source = Vec::new();
        file.read_to_end(&mut source).map_err(PluginLoadError::ReadError)?;

        Self::load_from_raw(source.as_slice(), Some(path.to_path_buf()))
    }

    /// Load a plugin from a byte slice
    pub fn load_from_raw(
        file: &[u8],
        path: Option<std::path::PathBuf>,
    ) -> Result<Self, PluginLoadError> {
        let mut lua = picc::Lua::full();

        // Enter a context
        let plugin = lua
            .try_enter(|ctx| {
                // Run the lua script in the global context
                let closure =
                    picc::Closure::load(ctx, path.as_ref().and_then(|p| p.to_str()), file)?;

                // Create an executor that will run the lua script
                let ex = picc::Executor::start(ctx, closure.into(), ());

                // Return the executor to ouside the scope. We must stash
                // it to allow it to escape the scope.
                Ok(ctx.stash(ex))
            })
            .map_err(PluginLoadError::LuaError)?;

        let table = Self::execute::<PluginTable>(&mut lua, &plugin).map_err(|e| match e {
            PluginRunError::Lua(e) => PluginLoadError::PluginTabError(e),
            PluginRunError::TimedOut => PluginLoadError::TimedOut,
        })?;

        Ok(Self {
            lua,
            table,
            path,
            next_interval_master_cycle: None,
            next_real_interval_instant: None,
            real_interval_origin: None,
            held_buttons: Rc::default(),
        })
    }

    /// The name to show for this plugin: its file name
    pub fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "<in-memory plugin>".to_owned())
    }

    /// Build a [`PluginPermRequest`] for this plugin
    pub fn perm_request(&self) -> PluginPermRequest<'_> {
        PluginPermRequest {
            plugin: self,
            show_none: false,
            outcome: gui::PermOutcome::Pending,
        }
    }

    /// Run the exit action registered in the plugin table
    pub fn run_exit(&mut self) -> Result<(), PluginRunError> {
        Self::run_option_lua(&mut self.lua, &self.table.exit)
    }

    /// Run the init action registered in the plugin table
    pub fn run_init(&mut self) -> Result<(), PluginRunError> {
        Self::run_option_lua(&mut self.lua, &self.table.init)
    }

    /// Run the default action registered in the plugin table
    pub fn run_default(&mut self) -> Result<(), PluginRunError> {
        Self::run_option_lua(&mut self.lua, &self.table.actions.default)
    }

    /// Run the default action registered in the plugin table
    pub fn run_on_instr(&mut self, opcode: u8, addr: SnesAddress) -> Result<(), PluginRunError> {
        Self::run_option_lua_with_args(
            &mut self.lua,
            &self.table.autoactions.on_instr,
            (opcode, addr.bank, addr.addr),
        )
    }

    /// Run the on_interval action registered in the plugin table, if any,
    /// passing it the amount of *emulated* time (in seconds, since
    /// `master_cycles` == 0)
    pub fn run_on_interval(&mut self, elapsed_seconds: f64) -> Result<(), PluginRunError> {
        let Some(interval_action) = self.table.autoactions.on_interval.as_ref() else {
            return Ok(());
        };
        Self::run_lua_with_args(&mut self.lua, &interval_action.action, (elapsed_seconds,))
    }

    /// Run the on_real_interval action registered in the plugin table,
    /// if any, passing it the amount of *real* (wall-clock) time
    pub fn run_on_real_interval(&mut self, elapsed_seconds: f64) -> Result<(), PluginRunError> {
        let Some(interval_action) = self.table.autoactions.on_real_interval.as_ref() else {
            return Ok(());
        };
        Self::run_lua_with_args(&mut self.lua, &interval_action.action, (elapsed_seconds,))
    }

    /// Run an Option-wrapped stashed lua function, returning Ok(())
    /// in case there was None
    pub fn run_option_lua<F>(lua: &mut picc::Lua, stashed: &Option<F>) -> Result<(), PluginRunError>
    where
        F: for<'gc> picc::stash::Fetchable<Fetched<'gc>: Into<picc::Function<'gc>>>,
    {
        let Some(stashed) = stashed.as_ref() else {
            return Ok(());
        };
        Self::run_lua(lua, stashed)
    }

    /// Run an Option-wrapped stashed lua function, returning Ok(())
    /// in case there was None
    pub fn run_option_lua_with_args<F, A>(
        lua: &mut picc::Lua,
        stashed: &Option<F>,
        args: A,
    ) -> Result<(), PluginRunError>
    where
        F: for<'gc> picc::stash::Fetchable<Fetched<'gc>: Into<picc::Function<'gc>>>,
        A: for<'gc> picc::IntoMultiValue<'gc>,
    {
        let Some(stashed) = stashed.as_ref() else {
            return Ok(());
        };
        Self::run_lua_with_args(lua, stashed, args)
    }

    /// Runs a stashed lua function with no arguments
    pub fn run_lua<F, R>(lua: &mut picc::Lua, stashed: &F) -> Result<R, PluginRunError>
    where
        F: for<'gc> picc::stash::Fetchable<Fetched<'gc>: Into<picc::Function<'gc>>>,
        R: for<'gc> picc::FromMultiValue<'gc>,
    {
        Self::run_lua_with_args(lua, stashed, ())
    }

    /// Runs a stashed lua function in the given lua context
    pub fn run_lua_with_args<F, R, A>(
        lua: &mut picc::Lua,
        stashed: &F,
        args: A,
    ) -> Result<R, PluginRunError>
    where
        F: for<'gc> picc::stash::Fetchable<Fetched<'gc>: Into<picc::Function<'gc>>>,
        R: for<'gc> picc::FromMultiValue<'gc>,
        A: for<'gc> picc::IntoMultiValue<'gc>,
    {
        let ex = lua.enter(|ctx| {
            let func = ctx.fetch(stashed).into();
            let ex = piccolo::Executor::start(ctx, func, args);

            ctx.stash(ex)
        });

        Self::execute(lua, &ex)
    }

    /// Runs an executor to completion and takes its result, like
    /// [`picc::Lua::execute`], but gives up after [`Self::MAX_RUN_TIME`]
    fn execute<R>(lua: &mut picc::Lua, ex: &picc::StashedExecutor) -> Result<R, PluginRunError>
    where
        R: for<'gc> picc::FromMultiValue<'gc>,
    {
        const FUEL_PER_STEP: i32 = 4096;

        let start = Instant::now();
        loop {
            let mut fuel = picc::Fuel::with(FUEL_PER_STEP);
            let finished = lua
                .enter(|ctx| ctx.fetch(ex).step(ctx, &mut fuel))
                .map_err(|e| picc::ExternError::from(picc::error::RuntimeError::new(e)))?;
            if finished {
                break;
            }
            if start.elapsed() > Self::MAX_RUN_TIME {
                return Err(PluginRunError::TimedOut);
            }
        }

        Ok(lua.try_enter(|ctx| ctx.fetch(ex).take_result::<R>(ctx)?)?)
    }
}

impl std::fmt::Display for PluginLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            PluginLoadError::OpenError(e) => write!(f, "failed to open plugin file: {e}"),
            PluginLoadError::BufCreationError(e) => write!(f, "failed to create read buffer: {e}"),
            PluginLoadError::ReadError(e) => write!(f, "failed to read plugin file: {e}"),
            PluginLoadError::LuaError(e) => write!(f, "lua error while loading plugin: {e}"),
            PluginLoadError::PluginTabError(e) => write!(f, "error reading plugin table: {e}"),
            PluginLoadError::TimedOut => write!(
                f,
                "the plugin file ran for more than {} seconds",
                Plugin::MAX_RUN_TIME.as_secs()
            ),
        }
    }
}

impl std::fmt::Display for PluginRunError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            PluginRunError::Lua(e) => write!(f, "{e}"),
            PluginRunError::TimedOut => write!(
                f,
                "it ran for more than {} seconds without finishing",
                Plugin::MAX_RUN_TIME.as_secs()
            ),
        }
    }
}

impl std::error::Error for PluginRunError {}

impl std::error::Error for PluginLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PluginLoadError::OpenError(e)
            | PluginLoadError::BufCreationError(e)
            | PluginLoadError::ReadError(e) => Some(e),
            // ExternError isn't guaranteed to impl Error; keep it in the Display
            // message above rather than exposing it as a source.
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use common::snes_addr;

    use crate::permission::Permission;

    use super::*;

    #[test]
    #[cfg(target_family = "unix")]
    fn load_from_file() {
        let plugin = Plugin::load_from_file(Path::new("/dev/null"));

        assert!(
            matches!(plugin, Err(PluginLoadError::PluginTabError(_))),
            "loading from empty file should fail when reading the plugin tab",
        );
    }

    #[test]
    fn load_empty_plugin() {
        let plugin = Plugin::load_from_raw(b"return { permissions = {}}", None).unwrap();

        assert!(
            plugin.table.perms.is_none(),
            "empty perm table gives 0 permission"
        );
    }

    #[test]
    fn test_endless_loop_in_the_file_times_out() {
        let plugin = Plugin::load_from_raw(b"while true do end", None);
        assert!(matches!(plugin, Err(PluginLoadError::TimedOut)));
    }

    #[test]
    fn test_endless_loop_in_a_function_times_out() {
        let mut plugin =
            Plugin::load_from_raw(b"return { init = function() while true do end end }", None)
                .unwrap();
        assert!(matches!(plugin.run_init(), Err(PluginRunError::TimedOut)));
    }

    #[test]
    fn test_long_call_below_the_limit_finishes() {
        // needs many steps, but far less than the time limit
        let mut plugin = Plugin::load_from_raw(
            b"return { init = function() for i = 1, 5000 do n = i end end }",
            None,
        )
        .unwrap();
        plugin.run_init().unwrap();
        plugin.lua.enter(|ctx| {
            assert!(matches!(
                ctx.get_global_value("n"),
                piccolo::Value::Integer(5000)
            ));
        });
    }

    #[test]
    fn test_name_is_the_file_name() {
        let load = |path| Plugin::load_from_raw(b"return {}", path).unwrap();
        assert_eq!(load(Some("dir/cheat.lua".into())).name(), "cheat.lua");
        assert_eq!(load(None).name(), "<in-memory plugin>");
    }

    #[test]
    fn invalid_plugin_table() {
        let plugin = Plugin::load_from_raw(b"return 42", None);

        assert!(
            matches!(plugin, Err(PluginLoadError::PluginTabError(_))),
            "load should fail: got a int instead of a table",
        );
    }

    #[test]
    fn invalid_perm_table() {
        let plugin = Plugin::load_from_raw(b"return { permissions = 42 }", None);

        assert!(
            matches!(plugin, Err(PluginLoadError::PluginTabError(_))),
            "load should fail: got a int instead of a perm table",
        );
    }

    #[test]
    fn basic_plugin_increment() {
        use piccolo::Value;

        let mut plugin = Plugin::load_from_raw(
            br#"
            return {
                permissions = "all",

                init = function()
                    i = 10
                   done = false
                end,

                exit = function()
                    done = true
                end,

                actions = {
                    default = function()
                        i = i + 1
                    end,
                },
            }"#,
            None,
        )
        .unwrap();

        plugin.run_init().unwrap();

        plugin.run_default().unwrap();
        plugin.run_default().unwrap();
        plugin.run_default().unwrap();

        // running on_instr should be a no-op
        plugin.run_on_instr(0, snes_addr!(0:0)).unwrap();

        plugin.lua.enter(|ctx| {
            assert!(matches!(ctx.get_global_value("i"), Value::Integer(13)));
            assert!(matches!(
                ctx.get_global_value("done"),
                Value::Boolean(false)
            ));
        });

        // after running exit we should see `done` set to true
        plugin.run_exit().unwrap();
        plugin.lua.enter(|ctx| {
            assert!(matches!(ctx.get_global_value("done"), Value::Boolean(true)));
        });
    }

    #[test]
    fn basic_autoactions() {
        use piccolo::Value;

        let mut plugin = Plugin::load_from_raw(
            br#"
            return {
                permissions = "all",

                init = function()
                   xce_counter = 0
                end,

                autoactions = {
                    on_instr = function(opcode, pb, pc)
                        if opcode == 0xFB then
                            xce_counter = xce_counter + 1
                        end
                    end,
                },
            }"#,
            None,
        )
        .unwrap();

        plugin.run_init().unwrap();

        plugin.run_on_instr(0xfb, snes_addr!(0:0)).unwrap();
        plugin.run_on_instr(0x00, snes_addr!(0:0)).unwrap();
        plugin.run_on_instr(0x30, snes_addr!(0:0)).unwrap();
        plugin.run_on_instr(0xfb, snes_addr!(0:0)).unwrap();
        plugin.run_on_instr(0xff, snes_addr!(0:0)).unwrap();

        plugin.lua.enter(|ctx| {
            assert!(matches!(
                ctx.get_global_value("xce_counter"),
                Value::Integer(2)
            ));
        });

        // run exit should be a no-op as there's none
        plugin.run_exit().unwrap();
    }

    #[test]
    fn on_interval_parses_and_runs() {
        use piccolo::Value;

        let mut plugin = Plugin::load_from_raw(
            br#"
            return {
                permissions = "all",

                init = function()
                    interval_count = 0
                    last_elapsed = -1
                end,

                autoactions = {
                    on_interval = {
                        seconds = 5,
                        action = function(elapsed_seconds)
                            interval_count = interval_count + 1
                            last_elapsed = elapsed_seconds
                        end,
                    },
                },
            }"#,
            None,
        )
        .unwrap();

        assert!(plugin.next_interval_master_cycle.is_none());
        assert_eq!(
            plugin
                .table
                .autoactions
                .on_interval
                .as_ref()
                .map(|t| t.interval_seconds),
            Some(5.0)
        );

        plugin.run_init().unwrap();

        plugin.run_on_interval(5.0).unwrap();
        plugin.run_on_interval(10.0).unwrap();

        plugin.lua.enter(|ctx| {
            assert!(matches!(
                ctx.get_global_value("interval_count"),
                Value::Integer(2)
            ));
            assert!(matches!(
                ctx.get_global_value("last_elapsed"),
                Value::Number(n) if n == 10.0
            ));
        });
    }

    #[test]
    fn on_interval_missing_fields_error() {
        let missing_seconds = Plugin::load_from_raw(
            br#"return {
                permissions = "all",
                autoactions = { on_interval = { action = function() end } },
            }"#,
            None,
        );
        assert!(
            matches!(missing_seconds, Err(PluginLoadError::PluginTabError(_))),
            "on_interval without `seconds` should fail to load",
        );

        let missing_action = Plugin::load_from_raw(
            br#"return {
                permissions = "all",
                autoactions = { on_interval = { seconds = 5 } },
            }"#,
            None,
        );
        assert!(
            matches!(missing_action, Err(PluginLoadError::PluginTabError(_))),
            "on_interval without `action` should fail to load",
        );
    }

    #[test]
    fn on_real_interval_parses_and_runs() {
        use piccolo::Value;

        let mut plugin = Plugin::load_from_raw(
            br#"
            return {
                permissions = "all",

                init = function()
                    real_interval_count = 0
                    last_elapsed = -1
                end,

                autoactions = {
                    on_real_interval = {
                        seconds = 5,
                        action = function(elapsed_seconds)
                            real_interval_count = real_interval_count + 1
                            last_elapsed = elapsed_seconds
                        end,
                    },
                },
            }"#,
            None,
        )
        .unwrap();

        assert!(plugin.next_real_interval_instant.is_none());
        assert!(plugin.real_interval_origin.is_none());
        // on_interval (emulated) should be untouched by an on_real_interval-only plugin
        assert!(plugin.table.autoactions.on_interval.is_none());
        assert_eq!(
            plugin
                .table
                .autoactions
                .on_real_interval
                .as_ref()
                .map(|t| t.interval_seconds),
            Some(5.0)
        );

        plugin.run_init().unwrap();

        plugin.run_on_real_interval(5.0).unwrap();
        plugin.run_on_real_interval(10.0).unwrap();

        plugin.lua.enter(|ctx| {
            assert!(matches!(
                ctx.get_global_value("real_interval_count"),
                Value::Integer(2)
            ));
            assert!(matches!(
                ctx.get_global_value("last_elapsed"),
                Value::Number(n) if n == 10.0
            ));
        });
    }

    #[test]
    fn on_interval_and_on_real_interval_are_independent() {
        use piccolo::Value;

        let mut plugin = Plugin::load_from_raw(
            br#"
            return {
                permissions = "all",

                init = function()
                    emu_count = 0
                    real_count = 0
                end,

                autoactions = {
                    on_interval = {
                        seconds = 5,
                        action = function() emu_count = emu_count + 1 end,
                    },
                    on_real_interval = {
                        seconds = 5,
                        action = function() real_count = real_count + 1 end,
                    },
                },
            }"#,
            None,
        )
        .unwrap();

        plugin.run_init().unwrap();

        plugin.run_on_interval(5.0).unwrap();
        plugin.run_on_real_interval(5.0).unwrap();
        plugin.run_on_real_interval(10.0).unwrap();

        plugin.lua.enter(|ctx| {
            assert!(matches!(
                ctx.get_global_value("emu_count"),
                Value::Integer(1)
            ));
            assert!(matches!(
                ctx.get_global_value("real_count"),
                Value::Integer(2)
            ));
        });
    }
}
