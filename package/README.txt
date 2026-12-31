SC2 PULSE 2.0.0
Steam Controller (2026) | Windows x64 | Compatible LARP ports

Hold LT and tilt the controller to aim. Release LT to stop gyro input.
SC2 Pulse sends the game's DualSense haptics to the corresponding left and
right grips. Trigger vibration plays on the matching trackpad. Trigger
resistance alone stays silent.

BEFORE INSTALLING
Use the Steam Controller's wireless receiver. A direct USB cable and Bluetooth
are unsupported. Use a LARP port that supplies SDL3.dll and loads DLLs from mods.
Use only one controller haptics mod at a time. If yours already has built-in support,
try it first. A game update or port update may affect compatibility.

INSTALL
1. Close the game and launcher. Extract the ZIP.
2. Open the extracted mods folder. Copy only SC2Haptics.dll and SC2Haptics.ini
   into your port's mods folder. Create that folder if needed.
   Tequila Native: put mods beside tequila.exe, in the main Tequila folder.
   LMB: use mods in the LMB folder. Vodka: use mods beside vodka.exe.
3. Connect your controller through the receiver, launch and press a button.
4. Hold LT on foot and tilt without moving the right stick. Release LT.
   Drive or fire to check grip feedback.

TEST STATUS
Tequila Native 1.0.1-rc1: tested in-game. Both grips acknowledged playback
and the game received gyro camera movement.
LMB 0.9.0 and Vodka 0.8.1: tested with simulated hooks outside the game.
Vodka Continued and other forks: unverified.

SETTINGS
Close the game before editing SC2Haptics.ini. Remove the leading semicolon
from a line to enable it. For gentler grips try SC2H_GAIN_PERCENT = 150.
For slower gyro aiming try SC2H_GYRO_X = 75 and SC2H_GYRO_Y = 75 on two lines.
The launcher vibration slider does not control grip strength. If PS5 feel
is explicitly disabled, the mod respects that choice.

TROUBLESHOOTING
- No feedback? Look for SC2Haptics.log beside the DLL. The log starts over
  on each launch. Check for "sdl: attached", "title: in:",
  and "stream confirmed by both grips" after an effect.
- No aiming? Check for "gyro: on" and "gyro: first turn". The default LT
  threshold is 20%. Aim with the game window in focus.
- "standing down" means built-in SC2 support was detected. A line containing
  "NOT" identifies a part that failed to load.
- Double input or missing controls? Try disabling Steam Input for this game.
  If another SDL pad takes over, press a button on your Steam Controller.
  Controllers read outside SDL may not pause the mod.
- For a bug report, include the port version, renderer and the
  relevant log lines. Remove device paths and serial numbers before sharing.

UPDATE OR REMOVE
Back up your INI before updating. To uninstall, close the game and remove
SC2Haptics.dll and SC2Haptics.ini from mods. You may also delete the log.

SOURCE AND LICENSE
SMT | GPL-3.0-or-later. See LICENSE.txt and THIRD-PARTY.txt.
The source folder contains the build instructions and code. No game files
are included. Independent community project.
