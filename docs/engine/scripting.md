# Scripting

The game's scripts are Papyrus programs, compiled to `.pex` files. The engine
runs them as the original does: records and placed references attach scripts,
the engine tells them what happens, and what they ask for becomes engine
actions.

## Modules

| Module | Responsibility |
|---|---|
| `papyrus/` | Reading and linking `.pex` files, the virtual machine, the native functions and the boundary to the host |
| `rendering/script_link/` | `ScriptLink`, the seam between the engine and the machine |
| `assets/script_files.rs` | Reading compiled scripts from `assets/scripts/`, ahead of need |
| `assets/db/scripts.rs` | The script tables of the database |

`papyrus/` does not depend on engine state. It asks the world through the
read-only `HostView` and the quest functions of `QuestHost`, and it answers with
`ScriptEffect`s (`papyrus/effects.rs`). The tests of the machine run against
fakes of these.

## Machine

`ScriptVm` loads a script by name with its parents on first use and keeps every
outcome. The `.pex` loader reads format version 3.9. A script runs on a stack
of its own per event or call. Latent calls (`Utility.Wait`, timers, calls that
wait for the host) park their stack until the machine or the host completes
them.

An error ends the stack it happened on and is logged, never raised into the
frame. Safety limits on call depth, string length and array length end a runaway
stack the same way.

A native function is bound by the declaring script and function name
(`papyrus/natives/`). A call of a native the engine does not implement warns
once, counts the call, and returns the default of the function's return type.

## Frame budget

Everything the engine tells the scripts waits in the link's queue (the
foreground queue). The update feeds the queue into the machine and runs the
scripts together within one budget: `fUpdateBudgetMS` from `[Papyrus]` in the
game INI, 1.2 ms where no INI sets it (`rendering/script_link/budget.rs`).
Work left over waits for the next frame.

Scripts of persistent references attach in a second, start-up queue that is
served only while the foreground queue is empty. Work that addresses such a
reference first moves its attach into the foreground queue, so `OnInit` always
comes before anything else it hears.

## Data

Scripts are off when the install has no script tables. The script data comes
from three readers:

- The cell worker reads, with every full-detail cell, the scripts of its
  references (the base form's and the reference's own), their linked references
  and the base record types.
- The start-up thread reads the scripts of the persistent references and of
  every quest, alias and stage fragment.
- Both read the compiled scripts ahead: the scripts an attach names, their
  parents and the scripts their code names, a bounded number of steps deep. The
  main thread only links and attaches. A script nobody read ahead is read on the
  frame thread and logged; a read or link that takes long is logged as a warning.

## Lifecycle

Scripts attach the first time their reference is known and stay attached for the
session. A reference's cell being drawn sends `OnCellAttach` and `OnLoad`;
leaving sends `OnUnload` and `OnCellDetach`; `OnInit` runs once, at the attach.
`OnLoad` and `OnUnload` follow whether the reference's 3D is in the world: its
cell is drawn and it is enabled.

Quest and alias scripts attach when the quest system lists its quests. The new
game begins once they ran `OnInit`, so the quest conditions that read script
variables can be answered (`rendering/new_game.rs`).

References attach and run `OnInit` before the new game has begun. Until the
scripts are released, their other handlers run only for an event a script's own
call raised (an `Enable`, an `Activate`); what the world, the player and
animations raise for them, their timers and the engine's answers to their waits
come after it.

## Events

| Event | Sent when |
|---|---|
| `OnActivate` | The player activates a reference. The scripts of an alias that holds the reference hear it as well. |
| `OnOpen`, `OnClose` | An activated door or lever, or a door a script opened or closed, finishes its motion. |
| `OnTriggerEnter`, `OnTriggerLeave` | The player's capsule crosses into or out of a trigger volume of a drawn scripted reference. |
| `OnAnimationEvent` | A clip of a reference reaches a text key, for scripts that registered for it with `RegisterForAnimationEvent`. |
| `OnContainerChanged` | The player takes a scripted item. |
| Quest and alias events | The quest system reports them (`OnQuestInit`, `OnAliasInit`, `OnReset` and the like). A stage that is set runs the fragment functions of its log entries. |

Activation goes through the scripts first. A script that blocks activation
stops the engine's own action (teleport, clip). A destroyed or disabled
reference is no target: nothing hears of it and the crosshair shows no prompt.
Scripts never change what a reference is: a scripted item is still taken and a
scripted movable static still grabbed. Of scripted references, those whose base
record is a type the player activates (activators, furniture, doors,
containers, actors, terminals, flora) are activation targets.

Trigger volumes come from the reference's `XPRM` primitive (`placed_primitives`)
and from shapes of its model on a collision layer flagged as trigger volume that
the player sets off. The cell worker builds them in world space.
A collision marker's box is solid, not a trigger, unless its collision layer never touches the player;
a box on such a layer is not built.
A database without the `placed_primitives` table logs a warning naming it when the database opens, and no primitive becomes a
trigger volume; the volumes of model shapes are unaffected.

## Effects

`ScriptEffect`s become `EngineAction`s in `ScriptLink::tick`:

- Notifications and message boxes become HUD lines; `Debug.Trace` goes to the log.
- `Enable` and `Disable` hide and show a reference of a drawn cell with its
  bodies and colliders, children of its enable parent included. The state
  lasts the session and is applied again when the reference's cell loads.
- `PlayAnimation` sends the name as an event to the reference's behavior graph
  when a graph owns its animation, matching the graph's event names in any
  ASCII case. Nothing moves an allow-listed reference whose graph is
  unavailable, and it refuses its clips; any other reference plays the clip of
  that name and holds its last pose. `PlayAnimationAndWait` waits for the event or
  text key of the given name, raised after its own request, in any ASCII case
  and without the blanks around it. It ends with false when the reference
  leaves the world (its cell unloads, or every cell is cleared), when it is
  disabled, when another animation replaces the one it waits on, and when its
  animation can no longer raise the event: its graph stopped or failed, or the
  reference was placed anew. On a graph it waits until the event comes, with
  no time limit, and ends with false at once when the graph ignores the name,
  fails to take it (the graph then stops, which ends the other waits on it
  too), or has no event or text key of the awaited name. On a clip it ends
  with false when the clip or the key is missing, or after the clip's length
  plus one second. The ends a graph causes are logged as errors (it ignores,
  fails or lacks the name, it stops or fails, or it is placed anew), the
  others as warnings.
- `Activate` runs the engine's default activation of the target, as the player
  would.
- `SetOpen` sends a drawn animated door to the open or closed state it
  names. A door already there or on its way there is left alone; one moving
  the other way turns round.
- `MoveTo` with the player as subject teleports the player to the target's
  position plus the offsets, onto the ground below it. With
  `abMatchRotation` the view turns to the target's heading. `MoveTo` uses the
  target's placement from the data, not its live pose.
- `SetDisabledControls` carries the player controls scripts have switched off
  (see [Player controls](#player-controls)).
- `FadeScreen` starts the screen fade (see [Screen fade](#screen-fade)).
- `ForceWeather` sets the sky weather (see [Weather](#weather)).

## Player controls

A script takes controls away from the player through an `InputEnableLayer`
(`papyrus/natives/input_enable_layer.rs`). Each layer holds the controls it
switched off, and a control is off while any live layer holds it
(`papyrus/input_layers.rs`). A layer ends when its script deletes it or when
no script variable, stack or waiting event names it any more
(`papyrus/references.rs`), so a script that ends or is detached gives its
controls back.

The machine reports the combined set once per change as
`ScriptEffect::SetDisabledControls`; `State::disabled_controls` keeps it.
`rendering/script_controls.rs` applies it to the input:

| Control | Effect |
|---|---|
| Movement | No walking and no jump |
| Jumping | No jump |
| Sprinting, Running | No sprint |
| Sneaking | No crouch |
| Looking | Mouse motion does not turn the camera |
| Activate | The activate key does nothing |
| Menu | The Pip-Boy does not open |
| JournalTabs | The keys that open a Pip-Boy page directly do nothing |

The layer keeps the state of the other controls (Fighting, VATS, Favorites,
CamSwitch, FastTravel, ZKey) and answers queries about it, but the engine has
no input to take away for them.

## Screen fade

`Game.FadeOutGame(abFadingOut, abBlackFade, afSecsBeforeFade, afFadeDuration,
abStayFaded)` becomes `ScriptEffect::FadeScreen`. The call does not make the
script wait: `rendering/screen_fade.rs` times the delay and the fade on script
time, the world seconds `Utility.Wait` counts in, and every script shares the
one fade.

After the delay a flat colour ramps linearly over the duration, black or white
when `abBlackFade` is false. A fade-out goes to full cover and a fade-in back to
the picture. A call replaces the running fade and goes on from its cover. A
fade-out holds its cover with `abStayFaded`; without it the cover holds for
`FULL_COVER_HOLD_WITHOUT_STAY_SECONDS` and then cuts back to the picture, with
no ramp.

The cover is drawn over the world and under the HUD, the loading screen, the
menus and the developer UI (`rendering/screen_fade_frame.rs`). A black cover
takes the HUD's opacity down with it, to nothing at full cover, and brings up
the loading screen's busy glyph; a white cover leaves the HUD as it is
(`Cover::hud_opacity`). The capture cannot tell whether the original ties the
HUD to the fade or switches to a loading-style state: both give the same
pixels. A shot waits until no cover remains (`Blocker::ScreenFade`), so a fade
with `abStayFaded` blocks it until the shot's 300 s timeout (`SHOT_TIMEOUT`). The
Pip-Boy draws above the fade.

The rules below were measured on the original in the capture
`20261218-2206-qp_fade` and live in `rendering/screen_fade.rs`:

| Rule | Value |
|---|---|
| `FADE_IN_FROM_CLEAR_STARTS_COVERED` | true: a fade-in asked of a clear screen cuts to full cover (at +0.3 s), holds through the delay and then rises. |
| `FULL_COVER_HOLD_WITHOUT_STAY_SECONDS` | 0.15 s: a fade-out without `abStayFaded` cuts back 0.1 to 0.2 s after full cover. |
| `Cover::hud_opacity` | Black: 1 minus the cover. White: 1. The compass shows at 61 % at about 50 % black cover, is gone at full black and is at full brightness over full white. |

## Weather

`Weather.ForceActive(abOverride)` becomes `ScriptEffect::ForceWeather`. The link
looks the weather's form key up in the climate's `WeatherLibrary`
(`rendering/weather/force.rs`) and applies `WeatherEdit::Force`, which settles
the weather at once and ends a running transition. A weather the climate does
not pick from is logged and ignored.

## Developer tools

The "Scripts" section of the developer menu shows the machine's statistics:
budget, instances, live stacks, errors by class, the references the link knows,
and every unbound native with its call count. Everything the machine and the
link report is logged under the target `openfo4::papyrus`.
`OPENFO4_AUTO_ACTIVATE` activates references without input, see
[debugging](debugging.md#scripts).
