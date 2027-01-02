# Installer

The installer is the C# program in `src/installer/` that converts the user's
Fallout 4 install into the [install layout](../install-contract.md) the engine
reads. `install.cs` unpacks the payload and runs the pipeline, and
`InstallSession` owns one install's log, progress, window and exit code.

## Window

A setup view leads into a progress view, which offers Play once the install
finishes. The window runs on its own UI thread.

## Pipeline

The install runs as lanes in parallel (`pipeline/`). Each lane waits only on
gates, one-time "this part is done" signals, for what it reads. A lane that
fails also fails the lanes waiting on it, so nothing is left hanging.

The first real failure cancels the other lanes. Cancelling is not a failure.
The exit code is 0 when the install succeeded, 1 when it failed and 2 when it
was cancelled.

## Physics cache

`BakePhysicsCache` is the last step before cleanup. It is not an asset group,
so it runs on every install, even when every group is kept. Its lane waits for
the meshes, collision, tail (`FinalizeDatabase`) and scripts lanes, and the game files are already
installed by then. The step starts the installed `openfo4.exe` with
`--bake-physics-cache` and `OPENFO4_INSTALL_DIR` set to the install root, and
the engine writes `cache/` (see [simulation](../engine/simulation.md#collider-cache)).
The child runs at below-normal priority inside a Job Object (best effort: if the job cannot be created, a warning is
logged and the bake runs without it), holds
`MemoryEstimates.PhysicsCacheBakeBytes` of the memory budget while it runs, and
is killed when the install is cancelled.

A bake that fails fails the install (exit code 1): the executable is missing,
it cannot be started, it exits non-zero, or it exits 0 without a completion
line. The last lines of its stderr go into the error message.

The dev subcommand `physics-cache-only` runs just the game install and this
step against an existing install, with the folders given as for the other dev
subcommands (`--install-dir`, `--game-dir` or their variables). It replaces
`openfo4.exe` with the built engine's, lets the engine write `cache/physics`,
and leaves the ownership marker as it was. A missing built engine or a failed
bake gives exit code 1.

The engine reports on stdout, one flushed line each. The strings are defined in
`pipeline/physics_cache_protocol.cs`, and the engine's tests read that file to
stay in agreement.

| Line | Meaning |
|---|---|
| `physics-cache: total <n>` | Units of work, the step's progress total |
| `physics-cache: progress <k>` | Units completed so far |
| `physics-cache: up to date` | The stamp matched; nothing was baked |
| `physics-cache: done built=<n> reused=<n> bytes=<n> secs=<s>` | The bake finished |

## Memory

The install holds one memory budget, 80% of the effective memory limit (the
smaller of the physical memory and any Job Object or container limit), logged
at the start. Every memory-heavy unit (the ESM import, a video, an ffdec
process, an audio entry, a NIF, a Havok clip pack, a BA2 entry payload, the
collision worker pool, the physics cache bake) reserves its estimate from it before it runs and
releases it when it ends. `pipeline/memory_estimates.cs` holds the estimates.
A unit that fits while nobody waits is granted at once; otherwise it waits and
waiters are granted first-fit in arrival order. A waiter that has waited 30
seconds stops later waiters from being granted ahead of it, so a large unit
(the ESM import, a big Havok pack) cannot starve behind a stream of small ones.
A request above the budget is clamped, so it runs alone among the other work.
A gauge of the memory actually in use backs the estimates up, since they cannot
see the installer's own baseline, the runtime's free heap, child processes or
other programs. It reads the committed memory of the Job Object when the job
limit is the effective one (summing the private bytes of the job's processes if
the system does not report that figure), and the used physical memory otherwise
(which counts other programs). A unit is granted when the reserved bytes plus
the measured bytes plus its request fit the budget. A unit that has already
materialized is counted in both terms, which is deliberately conservative.
While a unit waits only because of the measurement, the budget re-reads the
gauge every 250 ms, logs it (at most once per ten seconds), and compacts the GC
heap at most once per second, and only when the runtime holds at least 64 MB
of unused memory. With no transient reservation held, the heap is compacted when
due and the gauge read again; only a unit that still does not fit is granted
anyway, one at a time, so memory the install does not control cannot stall it.
A gauge that fails after it has worked keeps its last reading (logged once).
On a machine with enough memory nothing waits.

The collision worker pool is a long-lived reservation: it is held while the
pool waits for streamed input and does not count as held work for the progress
guarantee. Two rules keep this free of deadlocks: a flow never waits for a
reservation while holding a transient one, and a long-lived reservation never
waits for work that itself needs one and stays a small share of the budget (the
pool takes at most 25%).

## Skipping and resuming

A conversion stamp lets an output be reused only if its sources and its
converter version are unchanged. Outputs are built next to their final place
and then renamed into it, so the next run sees either the complete new output
or the previous one. Each extracted archive gets a done-marker.

### Asset groups

An install over an existing one keeps or converts again whole asset groups,
never single assets. `pipeline/asset_groups.cs` defines the groups, each with an
id, a revision and the groups built from its output:

| Group | Covers |
|---|---|
| `shaders` | translated shaders |
| `interface` | fonts, UI layout documents, Pip-Boy art |
| `audio` | converted sound, music and voice lines |
| `video` | converted video |
| `meshes` | GLB models, including the skeleton GLBs |
| `collision` | collision sidecars next to the GLBs |
| `animations` | clip packs and their index, behavior graph JSON, the model-to-graph index |
| `textures-database` | textures and `data.db` |
| `scripts` | compiled scripts and the script tables of `data.db` |

`animations` and `textures-database` are built from the output of `meshes`, and
`scripts` from the output of `textures-database`: converting a group again
converts the groups built from it as well. Textures and the database are one
group because neither can run without the other. Texture bakes overwrite the
extracted pixels in place, the originals exist only in `staging/`, and the
database reads the bakes back. The `scripts` group is described in
[scripts.md](scripts.md).

Each group's revision is recorded in the
[install marker](../install-contract.md#install-marker) as the group finishes; a group is left out when an archive it reads failed to
extract in a way a rerun can repair, so the next install converts it again.
At the start of an install, a group whose recorded revision is missing or
differs from the installer's is converted again, together with every group built
from it. All other groups are kept, and the decision is logged. A marker with no
readable record, or whose recorded game language differs from the current one or
whose game-file fingerprint of the current format differs from the current one
(the files are compared by path and size, see the
[install marker](../install-contract.md#install-marker)), converts every group,
since a revision only vouches for the installer's side of a group's output. A
group that is converted again starts
from none of its previous output, so its conversion stamps cannot keep stale files. A kept
group's work is skipped.

A change to a group's converted output requires bumping that group's revision in
`asset_groups.cs`, so installs made by an earlier installer convert it again.
`ConverterRevisionPinsTests` ties the existing converter version constants to
their group's revision and fails when one changes without the other.

## Packaging

`build-release.ps1` builds a single executable that embeds a payload of the
runtime tools. On first run the payload is unpacked once per version. A
repository checkout uses the repository's files and the system's tools instead.
