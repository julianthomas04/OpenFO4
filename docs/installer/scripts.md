# Scripts

The `scripts` asset group gives the engine what it needs to run the game's
Papyrus scripts: the compiled scripts themselves and, in the database, which
scripts the records attach and with which property values.

## Compiled scripts

Every `.pex` below `Scripts\` in an archive of the game's Data folder, and every
loose `.pex` below `Data\Scripts`, is copied to `assets/scripts/` unchanged.
Where several sources hold the same script, the later one wins, in the game's
own order. An archive belongs to the plugin whose name it starts with, and
archives load in the order of their plugins: `Fallout4.esm`, the official
content masters, then the Creation Club plugins as `Fallout4.ccc` lists them.
Archives that belong to no plugin load last, and loose files override every
archive (`file_converters/scripts/script_archive_order.cs`). An archive entry
whose path would leave the scripts folder is skipped and listed.

## Script tables

The tables are read from `Fallout4.esm` like every other table. They are
refilled on their own, in one transaction, after the rest of the database
exists. `esm_schema.sql` documents the columns, the kinds of owner and the JSON
of the property values.

| Table | Holds |
|---|---|
| `script_attachments` | Each script a record attaches, with its flags and property values |
| `script_fragments` | The fragment functions of quests, scenes, packages, perks, dialogue infos and terminals |
| `placed_linked_refs` | The linked references of placed references |
| `form_keywords` | The keywords of every record that carries keywords |

A record whose script data Mutagen cannot read keeps no rows and is listed in
the summary.

## Conversion

The group depends on the database: it writes into it, so its lane waits for the
lane that finalizes the database and for the extraction of the meshes.
Converting `meshes` or `textures-database` again therefore converts `scripts`
again.

The game files fingerprint of the
[install marker](../install-contract.md#install-marker) does not cover the
archives of downloadable and Creation Club content, so a change to a script in
them is not detected. `scripts-only` refreshes it.

The dev subcommand `scripts-only` converts the group again on an existing
install, with the folders given as for the other dev subcommands. It takes the
group out of the marker, clears `assets/scripts/`, extracts the scripts, refills
the tables (creating those the database lacks) and records the group again. It
prints a summary: files and bytes written, scripts that several sources hold,
rows per table, per owner kind and per fragment kind, attached script names
without a compiled script, and the records it could not read. A failed run
leaves the group out of the marker and the tables as they were. The exit code is
0 on success, 3 when the install is complete but some records could not be read,
and 1 on failure.
