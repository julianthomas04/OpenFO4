# Database

The database lane reads `Fallout4.esm`, the game's main data file, into a SQLite
database that the engine queries.

## Loading

`ESMLoader` opens the data file through Mutagen, a C# library for Bethesda data
files, and runs its record processors in parallel. Each record type has a
processor that writes a shared row in `records` plus that type's own tables.
`RawEsmScanner` reads the file's bytes directly for data Mutagen doesn't expose.

Names in the game data are ids into per-language string tables. The installer
extracts the installed language's tables to resolve them.

## Schema

`file_converters/esm_schema.sql` defines the database, and the engine's tests build against the
same file. Every record has a row in `records`, keyed by its form key, which the
domain tables reference. Nested data is stored as JSON.

`collision_layers` rows carry the layer's Havok filter layer number (`layer_index`), its `flags`, and the
layers it collides with (`collides_with`, a JSON array of form keys in the record's order). A NULL
`collides_with` means the list is absent or unreadable, so what the layer collides with is unknown.
`flags` is the raw flag word: Trigger Volume 0x1, Sensor 0x2, Navmesh Obstacle 0x4.

`doors.bounds` and `statics.bounds` hold the record's object bounds as JSON with `Min` and `Max` points of `X`, `Y`,
`Z`, in Bethesda units (int16, Z up).
`doors.trigger_bounds` holds the same JSON for the volume that triggers an automatic door, measured from the editor-marker geometry of its model
(whole or fractional units); it is NULL for every other door.

`cells.name` is the cell's display name, NULL when it has none. `regions.name` is the region's name on the world
map, and `regions.map_priority` is its map priority; both are NULL for a region without a map entry.

`climates.data` is JSON with the climate's `Weathers` (each with `Weather`, `Chance` and optional `Global`), the
`SunriseBegin`, `SunriseEnd`, `SunsetBegin` and `SunsetEnd` times as `HH:MM:SS`, `MoonPhaseLength` (days each of the
eight moon phases lasts) and `Moons`, which has a boolean for each of `Masser` and `Secunda`. `ModelPath` is the lowercased sky model
(for example `sky\stars.nif`) and is absent when the climate has none.

`quests` rows carry the record's priority, its type name, its raw `flags` word and its story `event` (a four-character
type, NULL for none) and `quest_group`, its GNAM keyword (NULL for none). The tables that hang off a quest are `quest_text_globals`, `quest_stages`, `quest_log_entries`,
`quest_objectives`, `quest_objective_targets` and `quest_aliases`. Log entries and objective targets are numbered by
their own `id`, and `entry_index` and `ord` are positions in record order. Flag columns hold the raw word as read; the
schema file names the bits.

Each alias row carries exactly one fill shape, named by `fill_type`, and fills only that shape's columns. Conditions
that sit next to a shape belong to the alias; with no shape they are the fill itself (`conditions`), and with neither
the alias is `none`. An alias with two shapes stops the install. The data marks a reference alias as a collection with a separate id and
fill count; such an alias is one row with kind `collection` and that count in `max_initial_fill`. `quest_alias_forms` holds what an alias hands to the reference it fills,
by `kind`, and `quest_alias_linked_aliases` its keyword links.

These QUST subrecords are not read, so their data is not in the database; the names are the ones Mutagen gives them:

- `XNAM`, `QuestCompletionXp`: a global.
- `LNAM`, `Location`: a location.
- `SNAM`, `SwfFile`: the path of an swf file.
- `FLTR`, `Filter`: a filter string.

Every owner of conditions has its own table with the standard condition columns: `quest_dialogue_conditions`,
`quest_event_conditions`, `quest_log_entry_conditions`, `quest_objective_target_conditions` and
`quest_alias_conditions`. The last three are keyed by the row id of their owner. In every condition table, `param1_record`
and `param2_record` are set only when the function's parameter is a record, as Mutagen's parameter types say; for any other
parameter (a stage number, a packed event member, a variable name) they are NULL and `param*_num` or `param*_string` hold the value.

`location_ref_entries` holds the reference lists of a location (`static`, `unique` and `persistent`). `is_actor` is 1
for the actor-cell lists, 0 for the location-cell lists and NULL for the reference-cell lists.
Entries of an interior cell, which has no grid, carry (32767, 32767) in `grid_x` and `grid_y`.
`placed_location_ref_types` holds the location reference types of each placed reference, including hazards and the other
trap-kind references, which have no `placed_objects` row. Its job reads only the placed references, so reloading it leaves
`cells` alone.

These LCTN subrecords are not read, so their data is not in the database. Each has an actor-cell (`AC..`) and a location-cell
(`LC..`) form, and the encounter cell also a reference-cell (`RC..`) form; the names are the ones Mutagen gives them:

- `LCID`, `ACID`, `LocationCellMarkerReference`: marker references.
- `LCEC`, `ACEC`, `RCEC`, `LocationCellEncounterCell`: a location with a list of cell coordinates.
- `LCEP`, `ACEP`, `LocationCellEnablePoint`: an actor and a reference with a cell grid.

`placed_primitives` holds the `XPRM` primitive of each placed reference the cell load keeps: its shape (`type`: 0 none, 1 box, 2 sphere,
3 plane, 4 line, 5 ellipsoid), bounds, display colour, the unknown float behind the colour and its collision layer (`collision_layer`, the `XTRI` index into
`collision_layers.layer_index`, null when the reference has none). The plugin reader library doubles the
bounds it reads, so the stored bounds are a box's full edge length and a sphere's diameter, and the engine halves them. Its job reads
only the placed references, so reloading it leaves `cells` alone.

`npcs.template` is the NPC's `TPLT` template and `npcs.template_flags` its raw template-use word, which says which of the 13 template
slots the NPC inherits. `npc_template_actors` holds the actor each slot names, one row per slot whose `TPTA` entry is set; slot `n` is
flag bit `1 << n`. `npcs.keywords` is a JSON array of the NPC's keyword form keys in record order, NULL when it has none. The `NPC_`
job fills all four.

`scenes.quest` is the scene's parent quest, NULL when the record names none. `dialog_topics.quest` is the topic's quest, and
`topic_infos` pairs each `dialog_responseses` row with the topic it sits under. `packages.owner_quest` is the quest a package
belongs to, NULL when it names none. `globals.constant` is 1 for a global with the constant record flag.

The `SCEN` job writes a scene with its keywords, conditions, actors, phases and actions, each action's type-specific fields in
`scene_actions` and its lists in the `scene_action_*` tables. `scene_actions` is keyed by an action's place in the record,
`ord`, because its `INAM` index repeats within some scenes; the `scene_action_*` tables refer to it by `action_ord`. The `SCQS`
stages of a scene, a phase and a timer action are NULL where the record stores -1. `topic_infos.ord` is an INFO's place under its topic and `topic_infos.flags` its `ENAM` flags.
`info_responses` holds one row per response, with the INFO's speaker and output model on every row and the response's `WZMD`
Stop on Scene End mark in `stop_on_scene_end`, and `topic_info_conditions`
the INFO's conditions.

The story manager's `story_manager_nodes` holds one row per event, branch and quest node, told apart by `kind`; its
`story_manager_node_quests` and `story_manager_node_conditions` hold a quest node's quests and every node's conditions.
Both `hours_until_reset` columns hold the float as the file stores it, whereas Mutagen hands out the per-quest value divided by 24.
`parent` is NULL for an event node, which names a fixed id that is no record, and `previous_sibling` is the stored link,
which can name a node of another parent. `event` is the four-character code of an event node. A `GetEventData` condition
stores the event function in the low 16 bits of `param1_num` and the two characters naming the event member in the high 16 bits.

`messages.body` is the message's text.

`placed_objects.lock_level`, `lock_key` and `lock_flags` are the reference's lock data (XLOC): the level byte, the key's
form key and the flag byte, stored as the record library's `LockData.Flag` numbers it (Leveled Lock is 0x1 there; the raw byte of
leveled locks in the game's data is 4, so the stored value's relation to the raw byte is unverified). All three are NULL for a reference without a lock, and `lock_key` is NULL
for a lock that names no key. The record pads each byte to four and the game's data leaves junk in the padding, so
only the low byte is kept. The level is stored as the record has it (1, 25, 50, 75 and 100 are the picking levels, 251 to 255
the special ones: Barred, Chained, Requires Terminal, Inaccessible and Requires Key, per
`Mutagen.Bethesda.Fallout4.LockLevel`) and nothing is derived from it. `placed_objects.owner_rank` is the faction rank the reference's
owner requires (XRNK): the reference's own, else its cell's when the reference has no owner of its own; NULL when absent.

`containers.flags` is the number of the flag enum `Mutagen.Bethesda.Fallout4.Container.Flag` as text: Allow Sounds
When Animation 0x1, Respawns 0x2, Show Owner 0x4. `containers.items` is a JSON array of `item` (form key) and `count`,
plus the entry's extra data (COED) when it has one: `owner` (the NPC or faction), `owner_global` (the global that gates
an NPC owner), `owner_rank` (the rank a faction owner requires) and `condition` (the item condition). Each key is absent
when the entry lacks it. `containers.take_all_sound` is the form key of the sound Take All plays and `containers.filter_list`
that of the form list restricting what may be stored in the container; both are NULL when absent.

`leveled_items.flags` is the number of `Mutagen.Bethesda.Fallout4.LeveledItem.Flag` as text: Calculate From All Levels
Less Than Or Equal Player 0x1, Calculate For Each Item In Count 0x2, Use All 0x4. `leveled_items.entries` is a JSON array
of `ref`, `level` and `count`, plus `chance_none` (a percent) for an entry whose chance none is not zero.
`chance_none_global` is the form key of the global that stands for the list's chance none and `max_count` the largest
count of a roll (0 on most vanilla lists, meaning of 0 unverified); both are NULL when the list has none.

The script tables (`script_attachments`, `script_fragments`,
`placed_linked_refs` and `form_keywords`) are not part of the import that builds
the database. The `scripts` group fills them afterwards, see
[scripts.md](scripts.md).

## Finalization

Material swaps are resolved at install time into final texture paths, so the
engine only matches strings. Once the database and the converted assets both
exist, a final lane fills in what depends on both: colour-variant swaps, links
to distant low-detail models, distant water and normalized model paths.
