# Quests

The quest system (`sim/quests/`) holds the live state of every quest, the
operations that change it and the Story Manager that starts quests from events.
It is plain data inside the [simulation](simulation.md). The script machine
(see [scripting](scripting.md)) reaches it through the functions and queues
described in [the script seam](#the-script-seam).

## Without scripts

The quest system itself does everything the data decides: starting, stopping
and resetting quests, setting stages, choosing log entries, showing, completing
and failing objectives, filling aliases and dispatching story events. It
evaluates the conditions the data attaches to all of these.

What a script would do is left undone where scripts are off, or where a call
runs without them: no stage fragment, `OnQuestInit` or other handler runs.
Conditions that
read script variables (`GetVMQuestVariable`, `GetVMScriptVariable`) cannot be
answered. A condition that cannot be answered counts as not passed, and the
evaluation records which function it was. That is logged once per log entry or
reported as the reason a fill or a story node did not start anything.

Quest state is not saved.

## Start-up order

The database holds the quest tables only if the installer wrote them; without
them no quest exists. At startup the following is installed in this order, and
none of it evaluates a condition, starts a quest or queues an event:

1. The globals.
2. The quest catalog (`QuestSystem::install`): one stopped state per quest.
3. The world facts (`WorldFacts`): the references, cells, locations and NPC
   bases that fills and conditions read.
4. The Story Manager tree.

`begin_new_game` runs when a new game begins: at startup for a direct start, or
when the player picks a spawn from the menu. It runs once per new game, and in
this order:

1. Every start-game quest starts, in the order of `rules::start_order`. A quest
   that does not start is logged with the reason.
2. The engine begins to raise story events. Those it would have raised before
   are raised now, in the order they came, so a Story Manager condition that
   reads a script's variable sees the value the script has at the start of the
   game.
3. The commands of the `OPENFO4_QUESTS` switch run (see
   [debugging](debugging.md#quests)).

The first moment any quest condition is evaluated is step 1. The script
machine's attach pass for quest and alias scripts runs between the installs and
`begin_new_game`, and `begin_new_game` waits for it, so conditions read the
variables of scripts that ran `OnInit`.

Held until the new game has begun and its own events are translated: what the
world and animations raise and the engine's answers to latent waits. The game
start's own events are served first, then what was held, in the order it was
raised.

Not held, as the result of a script's own call: the fragments and quest events
of a quest it changed, the `OnLoad` or `OnUnload` of a reference it enabled or
disabled, a function it started with `CallFunctionNoWait`, an activation it
made.

## Quest state

`QuestState` (`sim/quests/state.rs`) holds one quest's run state (running or
stopped), whether it ever started, its completed, failed and tracked flags, the
stages done, the log entry each stage shows, the objective flags, the alias
contents and the snapshots of globals its text reads.

Each operation checks everything before it changes anything, so an operation
that returns an error leaves the state and both queues as they were.

### Start, stop and reset

A start fills the aliases (see [Aliases](#aliases)), reports `Started`, then
sets the stages flagged as startup stages. A stop sets the shutdown stages,
empties every alias and reports `Stopped`. A reset clears the progress (stages,
objectives, end flags) and starts the quest again only if it is start-game
enabled; any other quest stays stopped. A run-once quest that ran does not start again.

### Stages and log entries

Setting a stage marks it done. The current stage, which `GetStage` and
`GetCurrentStageID` answer, is the highest stage done, so setting a lower stage
later does not change it. The stage's log entries are the ones whose conditions
pass; the first of them is the one shown, and its flags can complete or fail the
quest. Setting a stage that is done is refused unless the quest allows repeated
stages.

Most log entries have no text, and many of those carry the complete or fail
flag, so an entry without text is the shown entry like any other. Every shown
entry is reported as a notice (`LogUpdated`) before the completion or failure it
causes. `SimWorld::quest_log_text` gives the entry's text with its tokens
resolved, and nothing for an entry without text.

### Objectives

An objective has three flags: displayed, completed and failed. Every change that
alters a flag is reported as a notice for the HUD. Objective targets name the
aliases whose references the objective points at.

## Aliases

An alias is a named slot a quest fills when it starts. It is a reference, a
location or a collection of references. Aliases fill in record order, and an
alias can read the decision made for an earlier one. `DataFiller`
(`sim/quests/fill.rs`) makes the decisions from the alias's `AliasFill`; the
start commits them only after every check passed.

| Fill type | Takes |
|---|---|
| `Forced` | The reference the data names. |
| `UniqueActor` | The one placement of the named actor; none or several is a failure. |
| `SpecificLocation` | The location the data names. |
| `External` | What an alias of another quest holds. |
| `FromEvent` | A member of the story event that started the quest. |
| `Create` | A new reference at or in the reference of an earlier alias. |
| `AliasLocation` | The location of a reference alias. |
| `LocationAliasRef` | A reference of a reference type in the location of a location alias. |
| `Conditions` | The first candidate that passes the alias's conditions; a collection takes every one. |
| `None` | Nothing: the data gives the alias nothing to hold. |
| `NearAlias` | Deferred. |

Every fill ends in one of these outcomes (`FillOutcome`):

- Filled, or created. A created reference gets a key `FF######` and is
  registered in the world facts; it is deleted when its quest stops, unless
  another alias still holds it. It exists as a record of the quest system only.
- Empty: the alias has no fill to run.
- Failed (`FillFailure`): the fill ran and found nothing it may take, for
  example no match, several candidates for a unique actor, a reference that
  starts disabled or dead or is reserved by another quest, an empty source
  alias, or a condition that could not be answered.
- Deferred (`DeferredFill`): the fill needs something the quest system is not
  handed, such as the loaded area, the player's place or a keyword narrowing,
  or it is a near-alias fill. This is the engine's gap, as opposed to a failure
  of the data.

Every alias that is not filled is reported with its reason, as the
`AliasFillCause` of the outcome. A required alias that is not filled refuses the
start with `StartError::AliasNotFilled`, naming the first such alias in record
order and its cause. An optional alias is recorded in the quest's
`unfilled_optional` with its cause, and the developer menu shows it.

A candidate whose conditions cannot be answered never reads as false. A fill
that needs a table or column the database lacks, or a fact the simulation does
not know, meets such candidates, and the two kinds of fill treat them
differently:

- A single-reference fill takes the first passing candidate, so an unanswered
  candidate that could pass may be the one vanilla takes. The fill stops and
  fails as a condition that could not be answered.
- A collection, whatever its fill type, takes every passing candidate, so an
  unanswered candidate only leaves a gap. The fill skips it, goes on, and logs
  how many it skipped at debug level. This is an engine choice for facts the
  simulation does not know, not a vanilla measurement.

A running quest's aliases can also change at any time through the functions of
the [seam](#the-script-seam). Every element that enters or leaves an alias is
reported as an event, and an alias with the Reserves flag keeps its references
from other quests' fills.

## Story Manager

The Story Manager (`sim/quests/story.rs`) starts quests from events. The tree
comes from the database: an event node per event code, branch nodes below it,
and quest nodes at the leaves. An event walks the tree of its code. A node whose
conditions fail stops the walk below it, a quest node starts its quests with the
event attached, and the event can fill the aliases of those quests that read it.

`raise_story_event` returns a `StoryReport`: the quests it started, and for
every node or quest that did not start anything, what stopped it
(`BlockedBy`): failed or unanswered conditions, the concurrent limit, a reset
still pending, an unknown quest, a start that failed with its error.

A story event has a four-letter code and members: `K1` a keyword, `L1` and `L2`
locations, `R1` and `R2` references, `F1` a form with its record type, `V1` and
`V2` integers. The events come from:

- Scripts, as `SCPT` through `send_story_event`.
- The engine (`sim/quests/engine_events.rs`): `CLOC` when the player's location
  changes, `AIPL` when an item joins the player and `REMP` when an item leaves
  them. The renderer reports the player's place each frame the world is shown
  (`observe_player_place`). `AIPL` is raised when the item is added, `REMP`
  once the world took a dropped stack.
- The debug switch, for any code (see [debugging](debugging.md#quests)).

## The script seam

The script machine sits between three things, and each is in
`sim/quests/`.

Functions. `natives.rs` holds every quest, alias and global function the script
side and the engine reach, as `SimWorld` methods. Each is a thin wrapper around
one `QuestSystem` operation. They are grouped as:

- install and new game (`install_quests`, `begin_new_game`, ...),
- quest: start, stop, reset, run state, stages, end, objectives,
- objects and owners: resolving form keys to quests and aliases, the quest that
  owns a scene, topic info or package, the aliases holding a reference,
- reference, location and collection aliases,
- globals,
- story events.

Two queues report what happened. Script events (`QuestEvent`: started, stopped,
reset, an element entering or leaving an alias, a stage set with its passing
log entries) are for the script side. They carry a sequence number that is
never reused in a session, and they are recorded only while
`set_quest_script_events` is on, which the script link does. Notices (`QuestNotice`) are for the engine's
own display: they are always queued and the renderer drains them each frame.
Neither queue drops anything, and either logs a warning when it grows long
because nobody drains it.

Script variables. Every operation that may evaluate conditions takes a
`ScriptContext`, which lends the `ScriptVariables` trait to read the variables
conditions ask about. It reads only and runs no script code. The new game and
the calls of scripts pass the machine's variables.

## Scenes

The scene runner (`sim/scenes/`) plays the scenes of the quests over the scene
catalog (`assets/db/scenes.rs`). `Scene.Start` is refused for a scene whose
quest is not running, whose conditions fail or that is playing already;
otherwise the scene plays from the next frame. `Scene.IsPlaying` is true from
the start until the scene ends or is stopped. The script link moves the runner
on each frame by its game time.

Phases run in record order. A phase whose start conditions fail is skipped. A
phase ends once every action that holds it open has completed and its
completion conditions hold. A looping action repeats until its phase ends and
does not hold it open. At a phase's start its On Start stage is set, then its
start fragment runs; at its end the end fragment runs, then its On Completion
stage is set. The scene's On Begin stage comes first and its On End stage last.
`Scene.Stop` ends the run without its On End stage and cuts its lines. A scene
stopped before it began sets no stage. A line cut from outside the scene ends
the run the same way, and so does the end of the scene's quest for a scene
flagged Stop on Quest End. A scene whose quest stops before the scene begins
ends the same way. Every other scene flag is logged once per scene as not
honoured, and so is every set phase flag, once per scene and phase. Each stage
and fragment is carried out as the runner reaches it, before the scene goes
on. A step after which the scene's quest no longer runs ends the scene the same
way, and a step of a quest that is not running is dropped. A line its phase
leaves behind stays with the scene until the line ends. When a scene ends, the
lines whose response is marked Stop on Scene End are stopped.

The runner carries out Dialogue, Timer and Start Scene actions. Any other type
logs a warning once per scene and type, and the action counts as completed.

- Timer: completes after its time in game seconds, drawn between its minimum
  and maximum when it has both, and sets its stage.
- Start Scene: starts each target scene whose conditions hold, at the target's
  phase, and completes at once.
- Dialogue: plays the responses of one INFO of its topic. That INFO is the first
  in record order whose conditions hold and that was not said already if it is
  Say Once; a random INFO is picked among the random INFOs that follow it up to
  the one ending the group. The action completes when the last response ends
  or a line is refused.

Lines go through the `LinePlayer` port (`sim/scenes/lines.rs`): a line is asked
for by INFO, voice type and response number, and its end comes back with its
token. A non-player speaker uses the INFO's speaker voice type and speaks at its
reference's position. A line is silent if the INFO names no speaker voice type
or its voice file is missing. Player lines are also silent. Lines wait for the
world reveal before starting; leaving the world stops them. Without an audio
device, a line waits for the file's real length. How the original handles the
reveal, leaving the world and a missing audio device is not observed. The output
model is the action's override, else the INFO's when its flags apply it.

## Rules to measure

The data does not settle every quest behaviour, for example what `Start()` on a
running quest returns or which log entry is shown when several pass. Each such
behaviour is one function in `sim/quests/rules.rs`, whose body is the first
reading and whose doc comment starts with "To measure", with the reading and
the evidence for and against it. A measurement against the original game
changes the body of one function and nothing else. The rules for the HUD words
and the player's view carry the same marker in `rendering/quest_feedback.rs` and
`sim/quests/player_view.rs`.

### Open items

A reference's location is the location of its cell; a reference in a
worldspace's persistent cell takes the location of the exterior cell at its
grid position (`location_cell_of_reference`). The data leaves these open:

- whether a keyword on a parent location counts for a reference in a child
  location,
- what a grid cell without a location means; the worldspace's location may
  apply,
- a location set on a single placed actor, which the installer does not
  extract,
- the location of an encounter zone, which the installer does not extract
  although the plugin sets it.

## What the player sees

HUD lines. `QuestFeedback` (`rendering/quest_feedback.rs`) turns the notices of
a frame into lines for a quest failing and for an objective shown, completed
or failed. A quest starting or completing gives no line; a shown objective is
the bare objective text, with or without a quest name. Lines made while the
world is hidden are held until it is shown. The leading words come from game settings (see
[debugging](debugging.md#quests)).

Visibility. A quest is visible to the player when it has a name, shows at least
one of its objectives and is running or ended. Only visible quests get HUD
lines or a Pip-Boy entry.

Pip-Boy. The quest list is rebuilt from the quest state each time the Pip-Boy
opens. An entry has the quest's name, the text of the latest shown log entry,
its displayed objectives and a target position for an objective when the world
facts know where its alias is. Tracking a quest there sets its tracked flag.
Texts have their tokens resolved from the quest's aliases and globals.

Quest targets. `SimWorld::quest_targets` lists a mark for each reference an
alias holds that a displayed, unfinished objective of a visible running quest
points at, where the world facts know its position.

## Debugging

`OPENFO4_QUESTS` and the "Quests" section of the developer menu start, stop and
advance quests, raise story events and dump the state as JSON. They are
described in [debugging](debugging.md#quests).
