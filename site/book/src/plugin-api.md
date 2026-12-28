# R-SNES Plugin API Documentation

R-SNES can load and execute lua plugins to extend the functionnality of games.

Plugins can access almost all parts of the emulated hardware as well as some elements of the host system (the user's machine). To get access to anything, a plugin has to request a permission, which will inform the user of what the plugin is trying to access.<br>
This is also meant to allow *you*, the plugin developer, to clearly express what your plugin requires, and what it doesn't, to make it easier for users to trust that your plugin won't do anything malicious (in cases where it doesn't even request permissions for things that can be harmful).

## Plugin table overview

Here's an example of what a plugin file looks like:

```lua
return {
    permissions = {},

    init = function() end,
    exit = function() end,

    actions = {},
    autoactions = {},
}
```

Basically, plugin files must end with a `return` statement which returns a "plugin table". You're free to declare global variables, functions and such before the return statement.

> [!NOTE]
> Any code you write before this `return` will run before the
> permission request pop-up, which means it will run without any
> permissions.<br>
> It's still fine to define functions which will use permissions
> if they're only called once the permissions are granted (called from
> functions passed into the plugin table)

The `permissions` field declares what permissions the plugin request, as described in [**Permission requests**](#permission-requests)<br>
`init` and `exit` are the very first and very last bits of code that your plugin will run with its granted permissions. `init` is run once, right after the plugin received permissions. `exit` is run once, just before your plugin is unloaded.<br>
A plugin can be loaded in the middle of a game, so `init` shouldn't assume that the game has just started.<br>
`actions` is a table which defines some functions that the user will be able to manually call, see [**Manual actions**](#manual-actions-user-run).<br>
`autoactions` defines functions which will called automatically by the emulator, see [**Autoactions**](#autoactions).

All of these fields can be omitted, in which case they will default to doing nothing.

> [!NOTE]
> If any of these functions raises an error, or runs for more than
> 5 seconds, the plugin is stopped and the error is shown to the user.
> `exit` is **not** run in that case. The time limit also applies to
> the code before the final `return`.<br>

## Permission requests

The permission table is how plugins describe what permissions they request to the user.

### Permission table syntax

Permission requests follow a permission tree, here's a simple
example of one:

```
+-foo
| +-a
| +-b
|
+-bar
|
+-baz
  +-c
  | +-ca
  | +-cb
  |
  +-d
    +-da
    +-db
```

For this simple example, let's say all the leaf nodes are booleans:

| Permission tree leaf node | Type |
|:--------------------------|:-----|
| `foo.a`                   | bool |
| `foo.b`                   | bool |
| `bar`                     | bool |
| `baz.c.ca`                | bool |
| `baz.c.cb`                | bool |
| `baz.d.da`                | bool |
| `baz.d.db`                | bool |

One way of requesting permissions with this permission tree is to
specify each field:

```lua
return {
    permissions = {
        foo = { a = true, b = true },
        bar = true,
        baz = {
            c = { ca = false, cb = false },
            d = { da = true, db = true },
        },
    },
}
```

R-SNES supports several ways to request these exact permissions in a more concise and forward-compatible way:

- To start with, since we request *everything* under `foo` and `baz.d`, and *nothing* under `baz.c`, we can use the `"all"` and `"none"` values which will recursively request either all or none of the leaf nodes:

  ```lua
  return {
      permissions = {
          foo = "all",
          bar = true,
          baz = {
              c = "none",
              d = "all",
          },
      },
  }
  ```

- If you really want to be explicit about requesting no permissions from `baz.c`, you can leave `c = "none"`, but you can get the exact same result by simply not mentioning `c` at all, nodes that are omitted default to their `"none"` (or `false` for bools) value:

  ```lua
  return {
      permissions = {
          foo = "all",
          bar = true,
          baz = {
              d = "all",
          },
      },
  }
  ```

- Lastly, you can replace instances of `node = "all"` (or `node = true`) with just `"node"`, to rewrite `baz.d` for example:

  ```lua
  return {
      permissions = {
          foo = "all",
          bar = true,
          baz = { "d" },
      },
  }
  ```

  By the same logic, you can even get it down to

  ```lua
  return {
      permissions = { "foo", "bar", baz = { "d" } },
  }
  ```

### Actual permission tree

```
+-internal
| +-cpu
| | +-registers
| |
| +-ppu
| | +-cgram
| |
| +-bus
| | +-read
| | +-write
| |
| +-input
| |
| +-emulator
|   +-dialog
|   +-pause
|
+-external
  +-filesystem
  | +-files
  |
  +-http
```

| Permission tree leaf node   | Type                                      | Functions/Objects injected           |
|:----------------------------|:------------------------------------------|:-------------------------------------|
| `internal.cpu.registers`    | bool\*                                    | [`rsnes.cpu`](#rsnescpu)             |
| `internal.ppu.cgram`        | bool\*                                    | [`rsnes.ppu.write_cgram`](#rsnesppu) |
| `internal.bus.read`         | bool\*                                    | [`rsnes.bus.read`](#rsnesbus)        |
| `internal.bus.write`        | bool\*                                    | [`rsnes.bus.write`](#rsnesbus)       |
| `internal.input`            | bool\*                                    | [`rsnes.input`](#rsnesinput)         |
| `internal.emulator.dialog`  | bool\*                                    | *nothing* (unimplemented)            |
| `internal.emulator.pause`   | bool\*                                    | *nothing* (unimplemented)            |
| `external.filesystem.files` | [filesystem request](#filesystem-request) | [`rsnes.fs.files`](#rsnesfsfiles)    |
| `external.http`             | bool\*                                    | *nothing* (unimplemented)            |

\* Fields noted "bool\*" are currently boolean (`true`/`false`) but may be split into more granular permissions in the future.

## Registering actions

Once your plugin has been granted permissions, R-SNES will start running the actions registered by the plugin each time they are triggered.<br>
There are two types of triggers: manual triggers (which come from the user), and "automatic" triggers which happen on certain events or at set intervals and run actions without user intervention.

### Manual actions (user-run)

Manual actions are declared under the `actions` table in the plugin table.

For now, it only accepts a single action saved as `actions.default` which is bound to run when the user presses the R (keyboard) key.

Example:

```lua
return {
    permissions = { internal = { ppu = { "cgram" } } },
    actions = {
        default = function()
            -- write full bright red to CGRAM index 0
            rsnes.ppu.write_cgram(0, 31)
        end
    }
}
```

You should be able to register more manual actions once <https://github.com/r-snes/r-snes/issues/252> is resolved.

### Autoactions

Autoactions allow you to register functions which will be called automatically without user intervention.

#### `autoactions.on_interval`

`on_interval` will run the registered function on a set interval, expressed as a number of seconds:

```lua
elapsed_secs = 0

return {
    permissions = {},
    autoactions = {
        on_interval = {
            seconds = 1,
            action = function()
                -- keep track of the number of seconds
                -- the script has run for
                elapsed_secs = elapsed_secs + 1
            end,
        },
    },
}
```

For now, only a single `on_interval` function can be registered, the ability to have several is tracked by <https://github.com/r-snes/r-snes/issues/253>.

#### `autoactions.on_instr`

`on_instr` runs the registered function on the start of each instruction executed by the CPU (about a million per second, varies depending on which instructions are run).

The function receives as parameter the opcode of the instruction that has just been read, and the value of PB and PC (which could also be obtained from [`rsnes.cpu`](#rsnescpu))

Here is an example plugin using `on_instr` to store the executed program in a table which could be used in other actions to inspect what the CPU is doing.

```lua
return {
    permissions = {},

    init = function()
        program = {}
        program_read = {}
        setmetatable(program_read, {
            __index = function() return 0 end,
        })
        i_count = 0

        track = true
    end,

    autoactions = {
        on_instr = function(opcode, pb, pc)
            if not track then
                return
            end

            i_count = i_count + 1
            local addr = (pb << 16) + pc

            program[addr] = opcode
            program_read[addr] = program_read[addr] + 1
        end,
    },
}
```

## R-SNES functions/objects

### `rsnes.cpu`

`rsnes.cpu` gives read-only access to all CPU registers and to the address bus:

| Field                   | Type    | Description                                                                        |
|:------------------------|:--------|:-----------------------------------------------------------------------------------|
| `cpu.pb`/`cpu.PB`       | Integer | **P**rogram **B**ank: bank number where the CPU is reading code                    |
| `cpu.pc`/`cpu.PC`       | Integer | **P**rogram **C**ounter: address within PB where the CPU is reading code           |
| `cpu.a`/`cpu.A`         | Integer | General purpose **A**cumulator                                                     |
| `cpu.x`/`cpu.X`         | Integer | Primary index register                                                             |
| `cpu.y`/`cpu.Y`         | Integer | Secondary index register                                                           |
| `cpu.d`/`cpu.D`         | Integer | **D**irect page register                                                           |
| `cpu.db`/`cpu.DB`       | Integer | **D**ata **B**ank register                                                         |
| `cpu.s`/`cpu.S`         | Integer | **S**tack pointer (within bank 0)                                                  |
| `cpu.p`/`cpu.P`         | Integer | **P**rocessor status register                                                      |
| `cpu.e`/`cpu.E`         | Boolean | **E**mulation bit (true when the CPU is in 8-bit compatibility ("emulation") mode) |
| `cpu.bus_bank`          | Integer | Bank number where the CPU is reading/writing in memory                             |
| `cpu.bus_addr`          | Integer |  Address within `cpu.bus_bank` where the CPU is reading/writing in memory          |

The values read are always up to date: reads in `rsnes.cpu` forward to reading directly from the CPU, and writes are ignored.

### `rsnes.ppu`

`rsnes.ppu` gives various accesses to the **P**icture **P**rocessing **U**nit, which is responsible for all the image rendering.

The PPU has 3 memory units which plugins can (**will** in the near future, a lot is still to do) interact with:

- [CGRAM](https://snes.nesdev.org/wiki/Palettes): color palette which stores 256 15-bit colours which sprites and backgrounds refer to by index to describes colours to render.
- VRAM: 64KiB memory region storing [tile data](https://snes.nesdev.org/wiki/Tiles) (which tiles exist) and [tile map](https://snes.nesdev.org/wiki/Tilemaps) (which tile data is used for each on-screen tile).
- [OAM](https://snes.nesdev.org/wiki/Sprites): sprite memory stores which tiles (from VRAM) sprites are made of and the position of sprites on screen

| Function                              | Arguments                                              | Return value |
|:--------------------------------------|:-------------------------------------------------------|:-------------|
| `rsnes.ppu.write_cgram(index, color)` | `index`: cgram index 0-255, `color`: 15-bit BGR colour | `nil`        |

([`read_cgram`](https://github.com/r-snes/r-snes/issues/246) and other functions [for VRAM](https://github.com/r-snes/r-snes/issues/247) and [OAM](https://github.com/r-snes/r-snes/issues/248) will come in the future)

### `rsnes.bus`

`rsnes.bus` gives full access to the entire addressable memory space, following the [SNES memory map](https://snes.nesdev.org/wiki/Memory_map):

- Cartridge:
  - ROM
  - S-RAM (save data)
- IO Registers
- RAM

| Function                       | Arguments                                                      | Return value              |
|:-------------------------------|:---------------------------------------------------------------|:--------------------------|
| `rsnes.bus.read(addr)`         | `addr`: global SNES address 0-0xFFFFFF                         | Read byte (Integer 0-255) |
| `rsnes.bus.write(addr, value)` | `addr`: global SNES address 0-0xFFFFFF, `value`: byte to write | `nil`                     |

> [!WARNING]
> Accessing the IO zone with `rsnes.bus` can have intricate side effects compared to other memory regions (i.e. even only reading certain registers can affect internal state, which could alter further reads from the CPU), so where possible you should use other functions such as `rsnes.ppu.write_cgram` to directly access the raw memory instead of going through the IO interface.

### `rsnes.input`

`rsnes.input` allows plugins to "press" controller buttons in place of the player

| Function                       | Arguments | Return value |
|:-------------------------------|:----------|:-------------|
| `rsnes.input.press_a()`        | *none*    | `nil`        |
| `rsnes.input.press_b()`        | *none*    | `nil`        |
| `rsnes.input.press_x()`        | *none*    | `nil`        |
| `rsnes.input.press_y()`        | *none*    | `nil`        |
| `rsnes.input.press_up()`       | *none*    | `nil`        |
| `rsnes.input.press_down()`     | *none*    | `nil`        |
| `rsnes.input.press_left()`     | *none*    | `nil`        |
| `rsnes.input.press_right()`    | *none*    | `nil`        |
| `rsnes.input.press_l()`        | *none*    | `nil`        |
| `rsnes.input.press_r()`        | *none*    | `nil`        |
| `rsnes.input.press_select()`   | *none*    | `nil`        |
| `rsnes.input.press_start()`    | *none*    | `nil`        |
|                                |           |              |
| `rsnes.input.release_a()`      | *none*    | `nil`        |
| `rsnes.input.release_b()`      | *none*    | `nil`        |
| `rsnes.input.release_x()`      | *none*    | `nil`        |
| `rsnes.input.release_y()`      | *none*    | `nil`        |
| `rsnes.input.release_up()`     | *none*    | `nil`        |
| `rsnes.input.release_down()`   | *none*    | `nil`        |
| `rsnes.input.release_left()`   | *none*    | `nil`        |
| `rsnes.input.release_right()`  | *none*    | `nil`        |
| `rsnes.input.release_l()`      | *none*    | `nil`        |
| `rsnes.input.release_r()`      | *none*    | `nil`        |
| `rsnes.input.release_select()` | *none*    | `nil`        |
| `rsnes.input.release_start()`  | *none*    | `nil`        |

### `rsnes.fs.files`

> [!WARNING]
> Filesystem access is still a work in progress (more than other things), the interface we currently expose is neither complete nor very practical, and it is subject to change

`rsnes.fs.files` gives access to individual files requested in `external.filesystem.files`

#### Filesystem request

For now, filesystem requests are of the form

```lua
return {
    permissions = {
        external = {
            filesystem = {
                files = {
                    ["filename1"] = <open_options>,
                    ["filename2"] = "all",
                    "filename3", -- defaults to "all" like regular perm nodes
                },
            },
        },
    }
}
```

The filenames (like `"filename1"`) can either be relative or absolute, which are both bad options, so we plan to improve things in the future.<br>
An absolute path would be something that starts with a `/` and then specifies a full path from the root of the filesystem, but this full path is OS-dependent, which would plugins non-portable.<br>
A relative path is something like we have in the example, it's basically any path which doesn't start with a `/` and is therefore relative to the current working directory of the R-SNES process, which will likely be unintuitive for users.<br>
Better options will come in future versions

`<open_options>` can have the following values:

| Open options | Description | Granted methods |
| :--------------- | :---------------------------------- | :---------------- |
| `"read_only"` | Open a file only for reading | `file.read` |
| `"create_only"` | Open a file only if doesn't exist already (can't read nor write existing files) | *all file methods* |
| `{ mode = "append_only", create = true/false }` | Open a file for writing only, only appending to a file if it exists (prevents erasing data in existing files). The plugin will be allowed to create a new file only if `create` is set to true.<br>`create` defaults to `false` if unspecified. | `file.write` |
| `{ mode = "truncate"/"append"/"start", create = true/false, read = true/false }` | Open a file for writing and optionally reading.<br>- `"truncate"` fully clears the file on open (as by `file.clear()`).<br>- `"append"` opens the file in append mode, meaning the file cursor is placed at the end of file so that calls to `file.write` append to the file leaving existing file contents intact.<br>- `"start"` Opens the file without clearing it and leaves the file cursor at the start of the file, meaning that `file.write` will overwrite existing file contents (if any) each time it is called, leaving potential existing contents past the file cursor untouched.<br><br>`create` behaves the same as for `"append_only"`.<br>`read` defaults to `false` if unspecified, and gives `file.read` when `true`. | `file.write`, `file.seek`, `file.truncate`, `file.clear`, optionally `file.read` |
| `"all"` | Equivalent to `{ mode = "truncate", create = true, read = true }` | *all file methods* |

#### File methods

All "methods" on files objects from `rsnes.fs.files` are free functions, they should be called with `file.method(...)` (and not `file:method(...)` as all standard lua I/O methods do)

| Method | Description |
| :------- | :------------ |
| `read(mode)` | [Standard lua `read` method](https://www.lua.org/manual/5.4/manual.html#pdf-file:read) **only `"a"` supported** |
| `write(contents, ...)` | [Standard lua `write` method](https://www.lua.org/manual/5.4/manual.html#pdf-file:write) |
| `seek(origin, offset)` | [Standard lua `seek` method](https://www.lua.org/manual/5.4/manual.html#pdf-file:seek) |
| `truncate(size)` | Resizes the file on disk to the specified integer `size` using [`set_len`](https://doc.rust-lang.org/std/fs/struct.File.html#method.set_len) (which calls [`ftruncate`](https://linux.die.net/man/2/ftruncate)). Leaves the file cursor at its current position, you may want to call `file.seek("set", size)` to put at the cursor at the new end of file, or `file.seek("set")` (the default value of `offset` is 0) to place the cursor at the start of the file. |
| `clear()` | Shortcut for `file.truncate(0); file.seek("set")` |
