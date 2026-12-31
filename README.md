# SC2 Pulse

**DualSense haptics and LT gyro aiming for the 2026 Steam Controller on Windows.** Tested in Tequila Native. Designed for compatible LARP ports.

SC2 Pulse sends the game’s **DualSense haptics** to the Steam Controller’s grips. Each grip plays its own channel. You can switch off ordinary rumble in the INI to feel the DualSense effects on their own.

Hold **LT** and tilt the controller to fine-tune your aim. Release LT to stop gyro input. Trigger vibration plays on the matching trackpad. Trigger resistance alone stays silent.

## Install

1. Download **[SC2-Pulse-2.0.0.zip](https://github.com/SMTxSMT/SC2-Pulse/releases/download/v2.0.0/SC2-Pulse-2.0.0.zip)** from [Releases](https://github.com/SMTxSMT/SC2-Pulse/releases/latest).
2. Close the game and launcher. Extract the ZIP to a temporary folder.
3. Copy **SC2Haptics.dll** and **SC2Haptics.ini** from the extracted `mods` folder into your port’s `mods` folder. Create it if needed. On Tequila, put it beside `tequila.exe` in the main folder.
4. Connect the Steam Controller through its wireless receiver, launch normally, and press a button on the controller. For a first test, hold LT on foot and tilt with the right stick untouched. Drive or fire to check the grips.

```text
Tequila folder
|-- tequila.exe
|-- native/
`-- mods/
    |-- SC2Haptics.dll
    `-- SC2Haptics.ini
```

**Updating or removing:** Back up your INI before replacing it. To uninstall, close the game and remove the DLL and INI. You can delete the generated log too. No replacement game executable is needed.

## Compatibility

Requires **game build 1.0.2.1**, a Windows x64 port that loads DLLs from `mods` and supplies SDL3, and the **Steam Controller (2026)** on its wireless receiver. Bluetooth and a direct USB cable are unsupported.

| Port | Evidence for v2.0.0 | Install location |
| --- | --- | --- |
| Tequila Native 1.0.1-rc1 | Tested in-game. Both grips confirmed playback and LT gyro movement reached the camera. | `mods` beside `tequila.exe` |
| LMB 0.9.0 | Tested outside the game with a simulated launcher hook. In-game reports welcome. | `mods` in the LMB folder |
| Vodka 0.8.1 | Tested outside the game with a simulated launcher hook. In-game reports welcome. | `mods` beside `vodka.exe` |
| Vodka Continued and other forks | Unverified. Compatibility depends on the loader, SDL3, and the game build. | Check the port’s mod instructions. |

Use one SC2 haptics implementation at a time. If your port already supports SC2 grips, start with its built-in support. A `standing down` log entry means this mod detected a built-in implementation and stopped. A launcher update can change compatibility.

## Tune the controls

Edit [SC2Haptics.ini](package/SC2Haptics.ini) beside the installed DLL. Remove the leading `;` from a setting, change its value, then restart the game. Environment variables with the same names take precedence.

| Setting | Default | What to try |
| --- | ---: | --- |
| `SC2H_GAIN_PERCENT` | 251 | Try 150 for gentler grips. |
| `SC2H_LOWPASS_HZ` | 1300 | Try 250 for a softer, deeper feel. |
| `SC2H_RUMBLE` | mix | Set to `off` to remove ordinary rumble from the grip stream. |
| `SC2H_RUMBLE_PERCENT` | 50 | Adjust the ordinary rumble mixed into the grips. |
| `SC2H_TRIGGERS` | on | Set to `off` to silence trigger effects on the trackpads. |
| `SC2H_GYRO_X` / `SC2H_GYRO_Y` | 100 | Change horizontal and vertical sensitivity independently. |
| `SC2H_GYRO_TRIGGER_PERCENT` | 20 | Raise this if aiming starts too early in the LT pull. |

The mod controls grip strength independently of the launcher’s rumble slider. It respects an explicit PS5 feel override of **Off**. Switching to another controller visible through SDL pauses SC2 output. Press a button on the SC2 to switch back. A DualSense read directly by the port outside SDL may go undetected by the mod.

## Troubleshooting

Open `SC2Haptics.log` beside the DLL after playing. The mod starts a new log each launch. Version 2.0.0 calls the DualSense signal `stereo haptics` in the log.

| Symptom | What to check |
| --- | --- |
| No log | Check the folder above, make sure the launcher loaded the mod, and check that the folder is writable. |
| Input repeats or stops | If Steam is running, disable Steam Input for this game and try again. |
| No DualSense haptics | Look for `sdl: attached`, `title: in:`, then `stream confirmed by both grips` after a vibration event. |
| No gyro | Look for `gyro: on` and `gyro: first turn`. Check LT travel and the wireless receiver. |
| A line says `NOT attached` or `NOT in` | Include the affected line and your exact port version in a report. |

**Reporting a port:** Use the [report template](REPORTING.md) to open an issue with the port name, version, Native or Classic renderer, game build, and what worked for each grip, LT gyro, and trackpads. Remove device paths, serial numbers, and usernames from log excerpts. Leave game files and saves out of the report.

## Build from source

Use 64-bit Windows, stable Rust with the MSVC toolchain, and Visual Studio C++ Build Tools with a Windows SDK. From the repository root:

```powershell
cargo test --locked --lib
cargo build --locked --release
```

The DLL is in `target/release/SC2Haptics.dll`. The release includes a source snapshot. To build the ZIP with Python 3, run `python package-release.py` after the release build.

## Credits and license

Published by [SMT](https://github.com/SMTxSMT). Based on work from the LARP community, including LMB, Vodka, Darner, and Tequila. Thanks to the maintainers and controller protocol researchers credited in [THIRD-PARTY.txt](package/THIRD-PARTY.txt).

[GPL-3.0-or-later](LICENSE.txt). This is an independent community mod. It runs in memory and writes a local diagnostic log. No game files or SDL runtime are bundled. Unaffiliated with Valve, the game’s creators, or the port maintainers.
