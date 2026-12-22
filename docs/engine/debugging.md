# Debugging

## Developer menu

The developer menu is an egui window available during gameplay. Esc frees the
mouse to use it, and common toggles also have hotkeys. It shows how long each
render pass takes on the GPU, and it can replace the final image with a
diagnostic view, such as surface colours only. Overlays draw normally invisible
data, such as collision and navmeshes, over the scene.

## Profiling

`OPENFO4_PERF_LOG=1` writes one line of frame statistics per second to the log.
`OPENFO4_EXPOSURE_TRACE=1` logs the exposure meter's measured and adapted luminance, the exposure and the adaptation step for each frame it metered. A readout arrives a few frames after the frame it was metered in (`metered_frame`), more at high frame rates; that frame's own line (`frame`) holds its step. Frames the meter did not run in leave a gap in `frame`.
Tracy can be used to profile the engine by building with the `tracy` feature.

## Logging

Each session writes a log to `<install>/logs/`, and only the most recent
sessions are kept. `RUST_LOG` sets the filter.

### Quests

`OPENFO4_QUESTS` holds quest commands separated by `;`. They run once, in written
order, in the menu start as well as with `OPENFO4_SKIP_MENU`. The commands before
the first `wait` run in the frame the new game begins, right after the start-game
quests started, whether or not the world is shown yet. `wait <seconds>` holds back
the commands after it until that many seconds have passed in frames where the
world is shown and the Pip-Boy is closed; the developer menu and other menus
do not hold a `wait`. The seconds may be
fractional, and `wait 0` lets the next such frame through. The commands between
two waits run in one frame. A capture that has to start on a visible world
begins with `wait 0`. Each command is logged with the frame number and the
game time, the seconds that counted, since the new game began. A command that
does not parse or that the quest system refuses is logged and the rest still
run. The developer menu shows the error of a refused command.

```
OPENFO4_QUESTS="start MQ102; wait 3; showobjective MQ102 10; wait 8; completequest MQ102; dump quests.json"
```

| Command | Effect |
|---|---|
| `wait <seconds>` | Holds back the commands after it, see above. |
| `start <quest>` | Starts the quest. |
| `stop <quest>` | Stops the quest. |
| `setstage <quest> <stage>` | Sets the stage, as the script function does. |
| `showobjective <quest> <index>` | Displays the objective. |
| `completeobjective <quest> <index>` | Completes the objective. |
| `failobjective <quest> <index>` | Fails the objective. |
| `completequest <quest>` | Completes the quest, as the script function does. Refused, and logged, if the quest completed or failed already. |
| `failquest <quest>` | Fails the quest, as a log entry with the fail flag does. Refused, and logged, if the quest completed or failed already. |
| `setactive <quest>` | Sets the quest's active flag, the one tracking it in the Pip-Boy sets. |
| `storyevent <CODE> [<member>=<value>...]` | Raises the story event with this four-letter code, as the engine does for `CLOC` (the player's location changed), `AIPL` and `REMP` (an item joined or left the player). The members are `K1` (keyword), `L1` and `L2` (locations), `R1` and `R2` (references), `F1` (a form, written `<RECD>/<form key>`) and `V1` and `V2` (integers); locations, references and keywords are form keys. The log names the quests the event started. |
| `dump <path>` | Writes the state of every quest that ran or changed as JSON. The path is the rest of the command, so it may hold spaces but no `;`, and quotes are part of it. A relative path is relative to the game's working directory. |

Story events that the engine raises itself are logged at debug level, with the
quests they started.

A quest is named by editor id (any case) or by form key. The "Quests" section of
the developer menu lists the quests that ran, and any quest whose editor id,
name or form key matches the search. It shows the current stage, run state,
objectives and alias fills, and has buttons for the same commands.

The HUD lines for quests take their leading words from the game settings
`sQuestFailed`, `sHUDCompleted` and `sHUDFailed`. A setting that is missing or blank is logged
once and its lines show the text alone.

### Scripts

The "Scripts" section of the developer menu shows the script machine's
statistics, see [scripting](scripting.md#developer-tools). The machine and the
script link log under the target `openfo4::papyrus`.

`OPENFO4_PAPYRUS_TRACE_CALLS=1` logs every native call with the script function
making it and the form its script is on: a call of a bound native at debug level,
a call of an unbound native at warn level only.

`OPENFO4_AUTO_ACTIVATE="<ref>[@<seconds>],..."` activates references in order
without input, as the player activates them with E: the scripts hear it first,
then the engine's default action runs, so a load door teleports. `<ref>` is a
placed reference's form key. `@<seconds>` makes a step due that many seconds
after the player spawned; a step without it is due 180 frames after the previous
step. A step waits while its reference is in no drawn cell or its door cannot
teleport yet, for 30 seconds at most, then it is skipped with a warning. An
entry that cannot be read is reported and left out.

## Environment switches

All environment switches start with `OPENFO4_`. An invalid value for an optional
switch logs a warning and falls back to the default.

`OPENFO4_AUDIO_EVENTS=<file>` writes one JSON line per sound the engine starts, stops or fails to play. The first line gives the sample rate and the Unix time at which the audio first rendered a block. Each event says which sample frame the audio had rendered when it was recorded, so `start + frame / sample rate` is the wall time, within one audio buffer. Under heavy load an event's frame is only a lower bound: in one run at full CPU load the menu music was heard 40 ms (four device callbacks) after its logged frame; the cause is not verified (probably command latency). `OPENFO4_AUDIO_WAV=<file>` writes the full mix as a 32-bit float stereo WAV. The frame index of the WAV is the same sample frame the events use, so an event can be looked up in the recording directly. If the recording ever falls behind, the dropped stretch is written as silence of the same length and an `audio.gap` line in the event file gives its position and length. Both files are created only once the audio device is open; with no device they are ignored and a warning is logged. A path that cannot be written stops the game at startup. The engine logs one line at startup naming both files.
