# Animation

`HavokAnimationStage` converts creature animations from Havok (`.hkx`, the
game's animation format) into glTF. The `.hkx` reader (`file_converters/havok/`) is written in
this repository.

The skeleton comes from the [mesh conversion](meshes-and-materials.md), so
animation waits for it, and clips are bound to the skeleton by bone name. Clips
are grouped into packs, with an index file that lists the packs and their clips.

Behavior graphs are converted to JSON as well. A creature's project, character
and behavior files are written below its folder under `assets/meshes/Actors`. A
folder outside `Actors` that holds a project file and a `Behaviors` folder is a
graph-only unit: it is converted the same way, without a skeleton, at the same
path below `assets/meshes`.

`behavior_graphs.json` in `assets/meshes` links each model to the graphs it
runs. It maps the model's path to an array of project paths, in the order the
model's NIF names them and without repeats. Both paths are relative to the
meshes folder, lower case and `/` separated; a model ends in `.nif` and a
project in `.hkx`. The converted project is the project path with `.hkx`
replaced by `.project.json`. The converted folders keep the archive's casing, so
a path is matched without regard to case. The index is read from the staged
NIFs, so it is written once all mesh archives are extracted. The index is not
written when a staged NIF cannot be read, unless the installer lists that model
as allowed to be unreadable. The list is empty.
