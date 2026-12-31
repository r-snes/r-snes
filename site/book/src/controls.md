# Controls and shortcuts

## Keyboard

The default layout is designed for AZERTY keyboards: the SNES buttons sit on the left hand, the D-pad on the arrow keys.

| SNES button | Key |
| :------------ | :---- |
| D-pad | Arrow keys |
| A | `D` |
| B | `S` |
| X | `Z` |
| Y | `Q` |
| L | `A` |
| R | `E` |
| Start | `Enter` |
| Select | `Right Shift` |

These keys are the defaults. The controls of both players and the shortcuts can be changed in the settings, see [Changing the controls](#changing-the-controls).

## Gamepad

Any controller supported by SDL2 works (Xbox, PlayStation, Switch Pro, most generic gamepads). Plug it in before or while R-SNES is running: it is picked up automatically.

Buttons are mapped by position, so the layout matches the original SNES controller:

| SNES button | Xbox-style controller |
| :------------ | :---------------------- |
| D-pad | D-pad or left stick |
| B (bottom) | A (bottom) |
| A (right) | B (right) |
| Y (left) | X (left) |
| X (top) | Y (top) |
| L / R | Left / right bumper |
| Start | Start / Menu |
| Select | Back / View |

## Shortcuts

| Action | Shortcut | Menu |
| :------- | :--------- | :----- |
| Open a ROM | `Ctrl+L` | File > Open ROM… |
| Close the ROM (or the open window) | `Esc` | File > Close ROM |
| Load a plugin (no ROM running) | `Ctrl+P` | File > Load plugin… |
| Quit | `Ctrl+Q` | File > Quit |
| Pause / resume | `P` | Emulation > Pause |
| Reset the console | `Ctrl+R` | Emulation > Reset |
| Run the plugin's action | `R` | Emulation > Run plugin action |
| Save the state of the game | `F2` | Emulation > Save state |
| Load the latest saved state | `F3` | Emulation > Load latest state |
| Undo the last load | `Ctrl+F3` | Emulation > Undo load |
| Choose a save state | `F4` | Emulation > Save states… |
| Show ROM information | `F1` | View > ROM information |
| Open the settings | `Ctrl+,` | Settings |
| Reload the configuration file | `Ctrl+T` | Settings > About > Reload |

Every menu entry shows its shortcut, and entries that can't be used right now are greyed out.

## Changing the controls

Open **Settings** in the menu bar (`Ctrl+,`). The **Input** tab lists the SNES buttons of the player picked at the top, and the **Hotkeys** tab lists the shortcuts. Each row shows the inputs bound to it, any of them works.

- Click a row, then press a key, a mouse button or a controller button, or push a stick or a trigger: it replaces the inputs of the row.
- **+** adds an input to the row instead, **×** removes one input, and **Clear** removes them all.
- Hold `Ctrl`, `Shift`, `Alt` or the Windows/Cmd key while pressing a key to bind the combination, like `Ctrl+L`. Pressing a modifier alone and releasing it binds the modifier itself.
- `Esc` stops waiting for an input, so it can't be bound from the settings.
- An input bound to several actions is outlined in orange. Hover it to see what else uses it.

Changes are only kept once saved: **Save** writes them to the configuration file, **Revert** throws them away, and **Reset to defaults** puts back the default inputs of the tab (in the Input tab, only those of the player shown).

### The configuration file

The settings are kept in `r-snes_config.toml`. The **About** tab of the settings shows where it is, with buttons to open it or its folder. It can also be edited by hand: **Reload** (`Ctrl+T`) reads it again, and saving from the settings keeps the comments written in it.

If the file has an error, R-SNES starts with the default settings, the **Settings** button turns orange and the **About** tab shows the error. Saving then asks before replacing the file.
