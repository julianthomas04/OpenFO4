//! The game's own compiled scripts against the virtual machine: every script is linked, then
//! instantiated with its attached property values and run through `OnInit` and every event it
//! handles. The tests print grouped findings, so they measure how far the machine gets with real
//! data; the runs fail on panics and on script errors beyond the measured counts, in total and per
//! error class. Every script runs against the quest system the engine has after a new game
//! begins, through the engine's own adapter. `OPENFO4_PAPYRUS_ERRORS_FILE=<prefix>` writes every error row to
//! `<prefix>.<run>.tsv`.
//!
//! Ignored by default (needs a converted installation with `assets/scripts` and
//! `assets/data/data.db`). Run with `OPENFO4_INSTALL_DIR=<install> cargo test --lib
//! papyrus::real_install_tests -- --ignored --nocapture --test-threads 1`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OpenFlags};
use tracing::field::{Field, Visit};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};

use super::class::{FunctionDef, ScriptClass};
use super::code::{Dest, Instr, Operand, Place};
use super::effects::NoSounds;
use super::library::{Library, LoadError};
use super::name::Name;
use super::natives::standard_entries;
use super::pex::{PexFile, Value as PexValue};
use super::properties::{PropertyInput, parse_properties};
use super::scheduler::InstructionBudget;
use super::test_vm::{FakeHost, host_form};
use super::types::TypeRef;
use super::value::Value;
use super::vm::ScriptVm;
use crate::assets::layout::{SCRIPTS_DIR, data_dir};
use crate::random::RandomSource;
use crate::rendering::script_link_access::{
    QuestSeam, installed_new_game_world, resolve_properties,
};
use crate::sim::SimWorld;

const EXAMPLES: usize = 3;
const TOP: usize = 20;

fn asset_root() -> PathBuf {
    crate::assets::resolve_asset_root(
        &crate::assets::AssetRootEnv::from_process(),
        Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .expect("set OPENFO4_INSTALL_DIR to a converted installation")
}

fn scripts_dir() -> PathBuf {
    asset_root().join(SCRIPTS_DIR)
}

fn database() -> Connection {
    let path = PathBuf::from(data_dir(asset_root().to_str().unwrap())).join("data.db");
    Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
}

/// Every script name of the folder (`a/b.pex` is `a:b`), sorted.
fn script_names(folder: &Path) -> Vec<String> {
    fn walk(folder: &Path, prefix: &str, found: &mut Vec<String>) {
        for entry in fs::read_dir(folder).expect("read the scripts folder") {
            let path = entry.expect("directory entry").path();
            let file = path.file_name().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                walk(&path, &format!("{prefix}{file}:"), found);
            } else if let Some(stem) = file.strip_suffix(".pex") {
                found.push(format!("{prefix}{stem}"));
            }
        }
    }
    let mut found = Vec::new();
    walk(folder, "", &mut found);
    found.sort();
    found
}

/// Reads scripts from the install as the engine will: lowercased path, `:` as folder separator.
fn folder_source(folder: PathBuf) -> impl Fn(&str) -> Option<Vec<u8>> + 'static {
    move |name: &str| {
        let relative = format!("{}.pex", name.to_ascii_lowercase().replace(':', "/"));
        fs::read(folder.join(relative)).ok()
    }
}

/// Counts with up to [`EXAMPLES`] example scripts per key.
#[derive(Default)]
struct Tally {
    entries: HashMap<String, (u64, Vec<String>)>,
}

impl Tally {
    fn add(&mut self, key: impl Into<String>, example: &str) {
        self.add_n(key, example, 1);
    }

    fn add_n(&mut self, key: impl Into<String>, example: &str, count: u64) {
        let entry = self.entries.entry(key.into()).or_default();
        entry.0 += count;
        if entry.1.len() < EXAMPLES && !entry.1.iter().any(|e| e == example) {
            entry.1.push(example.to_owned());
        }
    }

    fn total(&self) -> u64 {
        self.entries.values().map(|(count, _)| count).sum()
    }

    fn print(&self, title: &str, top: usize) {
        let mut rows: Vec<_> = self.entries.iter().collect();
        rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
        println!(
            "== {title}: {} total, {} distinct",
            self.total(),
            rows.len()
        );
        for (key, (count, examples)) in rows.into_iter().take(top) {
            println!("  {count:>7}  {key}  [{}]", examples.join(", "));
        }
    }
}

/// Replaces digit runs so messages that differ only in numbers group together.
fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_digits = false;
    for c in text.chars() {
        if c.is_ascii_digit() {
            if !in_digits {
                out.push('N');
            }
            in_digits = true;
        } else {
            in_digits = false;
            out.push(c);
        }
    }
    out
}

/// The innermost cause of a load error, with the chain of parents it came through.
fn root_cause(error: &LoadError) -> String {
    match error {
        LoadError::Parent { cause, .. } => format!("parent: {}", root_cause(cause)),
        other => normalize(&other.to_string()),
    }
}

// Linking

#[derive(Default)]
struct LinkReport {
    linked: u64,
    failed: Tally,
    unresolved_identifiers: Tally,
    scripts_with_unresolved_identifiers: Tally,
    unknown_types: Tally,
    cross_script_structs: Tally,
    struct_arrays: Tally,
    unknown_struct_types: Tally,
    unresolved_static_calls: Tally,
    unresolved_method_calls: Tally,
    unresolved_parent_calls: Tally,
    unresolved_properties: Tally,
    operand_shapes: Tally,
    odd_dest_types: Tally,
}

fn own_functions(class: &ScriptClass) -> Vec<Rc<FunctionDef>> {
    let mut functions: Vec<Rc<FunctionDef>> = class
        .default_functions
        .values()
        .chain(class.state_functions.values().flat_map(|f| f.values()))
        .filter(|f| f.script == class.name)
        .cloned()
        .collect();
    for property in class.properties.values() {
        if property.backing.is_none() {
            functions.extend(property.getter.iter().chain(&property.setter).cloned());
        }
    }
    functions
}

fn has_function_in_any_state(class: &ScriptClass, name: &Name) -> bool {
    class.default_functions.contains_key(name)
        || class
            .state_functions
            .values()
            .any(|functions| functions.contains_key(name))
}

impl LinkReport {
    fn check_type(&mut self, library: &mut Library, script: &str, ty: &TypeRef, owner: &Name) {
        match ty {
            TypeRef::Object(name) => {
                if let Err(error) = library.class(name) {
                    self.unknown_types
                        .add(format!("{name}: {}", root_cause(&error)), script);
                }
            }
            TypeRef::Struct(name) => {
                if &name.script != owner {
                    self.cross_script_structs.add(name.to_string(), script);
                }
                if library.struct_type(name).is_none() {
                    self.unknown_struct_types.add(name.to_string(), script);
                }
            }
            TypeRef::Array(element) => {
                if let TypeRef::Struct(name) = &**element {
                    self.struct_arrays.add(name.to_string(), script);
                }
                self.check_type(library, script, element, owner);
            }
            _ => {}
        }
    }

    fn operand_type(
        class: &ScriptClass,
        function: &FunctionDef,
        operand: &Operand,
    ) -> Option<TypeRef> {
        match operand {
            Operand::SelfRef => Some(TypeRef::Object(class.name.clone())),
            Operand::Local(index) => function.local_types.get(*index).cloned(),
            Operand::Member(slot) => class.variables.get(*slot).map(|v| v.ty.clone()),
            _ => None,
        }
    }

    fn check_function(
        &mut self,
        library: &mut Library,
        class: &ScriptClass,
        function: &FunctionDef,
    ) {
        let script = class.name.as_str();
        for ty in function.local_types.iter().chain([&function.return_type]) {
            self.check_type(library, script, ty, &class.name);
        }
        let mut operands: Vec<&Operand> = Vec::new();
        let mut dests: Vec<&Dest> = Vec::new();
        for instruction in &function.code {
            collect_operands(instruction, &mut operands, &mut dests);
            match instruction {
                Instr::CallStatic {
                    script: target,
                    function: name,
                    ..
                } => {
                    let found = library
                        .class(target)
                        .is_ok_and(|c| c.default_functions.contains_key(name));
                    if !found {
                        self.unresolved_static_calls
                            .add(format!("{target}.{name}"), script);
                    }
                }
                Instr::CallMethod {
                    function: name,
                    object,
                    ..
                } => {
                    if let Some(TypeRef::Object(ty)) = Self::operand_type(class, function, object) {
                        let found = if ty == class.name {
                            has_function_in_any_state(class, name)
                        } else {
                            library
                                .class(&ty)
                                .is_ok_and(|c| has_function_in_any_state(&c, name))
                        };
                        let known_type = ty == class.name || library.class(&ty).is_ok();
                        if known_type && !found {
                            self.unresolved_method_calls
                                .add(format!("{ty}.{name}"), script);
                        }
                    }
                }
                Instr::CallParent { function: name, .. } => {
                    let found = function
                        .parent
                        .as_deref()
                        .is_some_and(|p| has_function_in_any_state(p, name));
                    if !found {
                        self.unresolved_parent_calls
                            .add(format!("{}: {name}", function.name), script);
                    }
                }
                Instr::PropGet {
                    property, object, ..
                }
                | Instr::PropSet {
                    property, object, ..
                } => {
                    if let Some(TypeRef::Object(ty)) = Self::operand_type(class, function, object) {
                        let found = if ty == class.name {
                            class.property(property).is_some()
                        } else {
                            library
                                .class(&ty)
                                .is_ok_and(|c| c.property(property).is_some())
                        };
                        if !found && (ty == class.name || library.class(&ty).is_ok()) {
                            self.unresolved_properties
                                .add(format!("{ty}.{property}"), script);
                        }
                    }
                }
                Instr::ArrayCreate { dest, .. } if !matches!(dest.ty, TypeRef::Array(_)) => {
                    self.odd_dest_types
                        .add(format!("array_create into {}", dest.ty), script);
                }
                Instr::StructCreate { dest } if !matches!(dest.ty, TypeRef::Struct(_)) => {
                    self.odd_dest_types
                        .add(format!("struct_create into {}", dest.ty), script);
                }
                Instr::Is { target, .. } => self.check_type(library, script, target, &class.name),
                _ => {}
            }
        }
        let mut unresolved = false;
        for operand in operands {
            if let Operand::Unresolved(name) = operand {
                unresolved = true;
                self.unresolved_identifiers
                    .add(format!("{}: {name}", function.name), script);
            }
        }
        for dest in dests {
            if let Place::Unresolved(name) = &dest.place {
                unresolved = true;
                self.unresolved_identifiers
                    .add(format!("{} (written): {name}", function.name), script);
            }
        }
        if unresolved {
            self.scripts_with_unresolved_identifiers.add(
                if function.name.as_str().starts_with("On") {
                    "event handler"
                } else {
                    "function"
                },
                script,
            );
        }
    }

    fn check_class(&mut self, library: &mut Library, class: &ScriptClass) {
        let script = class.name.as_str();
        for variable in &class.variables {
            self.check_type(library, script, &variable.ty, &class.name);
        }
        for property in class.properties.values() {
            self.check_type(library, script, &property.ty, &class.name);
        }
        for structure in class.structs.values() {
            for member in &structure.members {
                self.check_type(library, script, &member.ty, &class.name);
            }
        }
        for function in own_functions(class) {
            self.check_function(library, class, &function);
        }
    }

    /// The operand kinds per opcode and position as the raw file stores them.
    fn record_shapes(&mut self, file: &PexFile, script: &str) {
        for function in file.functions() {
            for instruction in &function.instructions {
                let kinds: Vec<&str> = instruction.operands.iter().map(kind).collect();
                let varargs: Vec<&str> = instruction.varargs.iter().map(kind).collect();
                let mut varargs_summary: Vec<&str> = varargs.clone();
                varargs_summary.sort_unstable();
                varargs_summary.dedup();
                let key = format!(
                    "{} ({}){}",
                    instruction.opcode.mnemonic(),
                    kinds.join(", "),
                    if instruction.opcode.has_varargs() {
                        format!(" + [{}]", varargs_summary.join("|"))
                    } else {
                        String::new()
                    }
                );
                self.operand_shapes.add(key, script);
            }
        }
    }
}

fn kind(value: &PexValue) -> &'static str {
    match value {
        PexValue::None => "none",
        PexValue::Identifier(_) => "ident",
        PexValue::String(_) => "string",
        PexValue::Integer(_) => "int",
        PexValue::Float(_) => "float",
        PexValue::Bool(_) => "bool",
    }
}

fn collect_operands<'a>(
    instruction: &'a Instr,
    operands: &mut Vec<&'a Operand>,
    dests: &mut Vec<&'a Dest>,
) {
    match instruction {
        Instr::Nop | Instr::Jump { .. } => {}
        Instr::Arith { dest, a, b, .. }
        | Instr::Compare { dest, a, b, .. }
        | Instr::StrCat { dest, a, b } => {
            dests.push(dest);
            operands.extend([a, b]);
        }
        Instr::Not { dest, src }
        | Instr::INeg { dest, src }
        | Instr::FNeg { dest, src }
        | Instr::Assign { dest, src }
        | Instr::Cast { dest, src }
        | Instr::Is { dest, src, .. } => {
            dests.push(dest);
            operands.push(src);
        }
        Instr::JumpIf { condition, .. } => operands.push(condition),
        Instr::CallMethod {
            object, dest, args, ..
        } => {
            dests.push(dest);
            operands.push(object);
            operands.extend(args);
        }
        Instr::CallParent { dest, args, .. } | Instr::CallStatic { dest, args, .. } => {
            dests.push(dest);
            operands.extend(args);
        }
        Instr::Return { value } => operands.push(value),
        Instr::PropGet { object, dest, .. } => {
            dests.push(dest);
            operands.push(object);
        }
        Instr::PropSet { object, value, .. } => operands.extend([object, value]),
        Instr::ArrayCreate { dest, length } => {
            dests.push(dest);
            operands.push(length);
        }
        Instr::ArrayLength { dest, array } => {
            dests.push(dest);
            operands.push(array);
        }
        Instr::ArrayGet { dest, array, index } => {
            dests.push(dest);
            operands.extend([array, index]);
        }
        Instr::ArraySet {
            array,
            index,
            value,
        } => operands.extend([array, index, value]),
        Instr::ArrayFind {
            array,
            dest,
            element,
            start,
            ..
        } => {
            dests.push(dest);
            operands.extend([array, element, start]);
        }
        Instr::ArrayFindStruct {
            array,
            dest,
            value,
            start,
            ..
        } => {
            dests.push(dest);
            operands.extend([array, value, start]);
        }
        Instr::StructCreate { dest } => dests.push(dest),
        Instr::StructGet {
            dest, structure, ..
        } => {
            dests.push(dest);
            operands.push(structure);
        }
        Instr::StructSet {
            structure, value, ..
        } => operands.extend([structure, value]),
        Instr::ArrayAdd {
            array,
            element,
            count,
        } => operands.extend([array, element, count]),
        Instr::ArrayInsert {
            array,
            element,
            index,
        } => operands.extend([array, element, index]),
        Instr::ArrayRemoveLast { array } | Instr::ArrayClear { array } => operands.push(array),
        Instr::ArrayRemove {
            array,
            index,
            count,
        } => operands.extend([array, index, count]),
    }
}

/// Every entry of the native table names a function its script declares `native`: an entry for
/// a function the game implements in script (or does not declare) is never called.
#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn every_native_table_entry_is_a_native_of_the_installed_script() {
    let source = folder_source(scripts_dir());
    let mut failures = Vec::new();

    for entry in standard_entries() {
        let qualified = format!("{}.{}", entry.script, entry.function);
        let Some(bytes) = source(entry.script) else {
            failures.push(format!("{qualified}: the script is not installed"));
            continue;
        };
        let file = PexFile::parse(&bytes).unwrap_or_else(|error| panic!("{qualified}: {error}"));
        let wanted = Name::new(entry.function);
        let declared = file
            .objects
            .iter()
            .flat_map(|object| &object.states)
            .filter(|state| state.name.as_str().is_empty())
            .flat_map(|state| &state.functions)
            .find(|function| function.name == wanted);
        match declared {
            None => failures.push(format!("{qualified}: the script declares no such function")),
            Some(function) if !function.is_native => {
                failures.push(format!(
                    "{qualified}: the script implements it, it is not native"
                ));
            }
            Some(_) => {}
        }
    }

    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn every_installed_script_links() {
    let folder = scripts_dir();
    let names = script_names(&folder);
    assert!(!names.is_empty(), "{} holds no .pex file", folder.display());
    let mut library = Library::new(Box::new(folder_source(folder.clone())));
    let mut report = LinkReport::default();
    let mut panics = Vec::new();

    for name in &names {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if let Some(bytes) = folder_source(folder.clone())(name)
                && let Ok(file) = PexFile::parse(&bytes)
            {
                report.record_shapes(&file, name);
            }
            match library.class(&Name::new(name)) {
                Ok(class) => {
                    report.linked += 1;
                    report.check_class(&mut library, &class);
                }
                Err(error) => report.failed.add(root_cause(&error), name),
            }
        }));
        if outcome.is_err() {
            panics.push(name.clone());
        }
    }

    println!("scripts: {}", names.len());
    println!("linked: {}", report.linked);
    report.failed.print("link failures by reason", TOP);
    report
        .unresolved_identifiers
        .print("unresolved identifiers (function: name)", TOP);
    report
        .scripts_with_unresolved_identifiers
        .print("functions with an unresolved identifier, by kind", TOP);
    report
        .unknown_types
        .print("referenced types without a loadable script", TOP);
    report
        .unknown_struct_types
        .print("struct types that do not resolve", TOP);
    report
        .cross_script_structs
        .print("struct types of other scripts", TOP);
    report.struct_arrays.print("arrays of structs", TOP);
    report
        .unresolved_static_calls
        .print("static calls to a missing global function", TOP);
    report
        .unresolved_method_calls
        .print("method calls the declared type lacks", TOP);
    report
        .unresolved_parent_calls
        .print("parent calls without a parent function", TOP);
    report
        .unresolved_properties
        .print("property accesses the declared type lacks", TOP);
    report
        .odd_dest_types
        .print("create instructions into a non-matching type", TOP);
    report.operand_shapes.print("operand shapes by opcode", 200);
    println!("panics: {} {:?}", panics.len(), panics);
    assert!(panics.is_empty(), "linking panicked for {panics:?}");
}

// Running

/// Records every event the machine logs, with the script it names.
#[derive(Clone, Default)]
struct Captured {
    events: Arc<Mutex<Vec<(tracing::Level, String)>>>,
}

struct MessageVisitor {
    message: String,
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        }
    }
}

impl<S: tracing::Subscriber> Layer<S> for Captured {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut visitor = MessageVisitor {
            message: String::new(),
        };
        event.record(&mut visitor);
        self.events
            .lock()
            .unwrap()
            .push((*event.metadata().level(), visitor.message));
    }
}

impl Captured {
    fn drain(&self) -> Vec<(tracing::Level, String)> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

struct FirstDraw;

impl RandomSource for FirstDraw {
    fn below(&mut self, _: usize) -> usize {
        0
    }
}

/// The most derived class of the chain that declares native functions: the form kind a script
/// of this class is attached to.
fn native_type(library: &mut Library, name: &str) -> String {
    let Ok(class) = library.class(&Name::new(name)) else {
        return "ObjectReference".to_owned();
    };
    class
        .chain()
        .find(|c| {
            c.default_functions
                .values()
                .any(|f| f.is_native && f.script == c.name)
        })
        .map_or_else(|| "ObjectReference".to_owned(), |c| c.name.to_string())
}

/// The first attachment row of every script, by lowercased script name.
fn first_attachments(db: &Connection) -> HashMap<String, String> {
    let mut statement = db
        .prepare("SELECT script_name, properties FROM script_attachments ORDER BY rowid")
        .unwrap();
    let mut first = HashMap::new();
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap();
    for row in rows {
        let (name, properties) = row.unwrap();
        first.entry(name.to_ascii_lowercase()).or_insert(properties);
    }
    first
}

#[test]
#[ignore = "needs a converted installation with assets/data/data.db (OPENFO4_INSTALL_DIR)"]
fn every_attached_property_list_parses() {
    let db = database();
    let mut statement = db
        .prepare("SELECT script_name, properties FROM script_attachments")
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap();
    let (mut total, mut parsed) = (0, 0);
    let mut failures = Tally::default();
    for row in rows {
        let (script, json) = row.unwrap();
        total += 1;
        match parse_properties(&json) {
            Ok(_) => parsed += 1,
            Err(error) => {
                let text = error.to_string();
                let reason = text.split_once(": ").map_or(text.as_str(), |(_, r)| r);
                failures.add(normalize(reason), &script);
            }
        }
    }
    println!("property lists: {total}, parsed: {parsed}");
    failures.print("property parse failures by reason", TOP);
}

#[derive(Default)]
struct RunReport {
    scripts: u64,
    attached: u64,
    attach_failures: Tally,
    property_failures: Tally,
    errors: Tally,
    killed: Tally,
    warnings: Tally,
    unbound: Tally,
    bound: Tally,
    custom_handlers: u64,
    remote_handlers: u64,
    still_alive: Tally,
    instructions: u64,
    deepest_stack: usize,
    error_count: u64,
    scripts_with_errors: u64,
    /// Every error, counted where the machine raised it.
    error_rows: Vec<ErrorRow>,
    panics: Vec<String>,
}

/// Errors of one kind in one place of one run script.
struct ErrorRow {
    /// The script the run attached.
    script: String,
    /// `Script.Function` where the error happened (a parent's function, too).
    at: String,
    class: String,
    count: u64,
}

/// An argument for an event parameter of `ty`: the player for references, else the default.
fn event_argument(vm: &mut ScriptVm, ty: &TypeRef) -> Value {
    match ty {
        TypeRef::Object(name)
            if ["ObjectReference", "Actor", "Form"]
                .iter()
                .any(|t| Name::new(t) == *name) =>
        {
            vm.form_value(&host_form("player", "Actor"))
        }
        other => other.default_value(),
    }
}

/// Events the class handles (functions named `On...` in any state), with their parameter types.
fn handled_events(library: &mut Library, name: &str) -> Vec<(String, Vec<TypeRef>)> {
    let Ok(class) = library.class(&Name::new(name)) else {
        return Vec::new();
    };
    let mut events: BTreeMap<String, Vec<TypeRef>> = BTreeMap::new();
    for function in class
        .default_functions
        .values()
        .chain(class.state_functions.values().flat_map(|f| f.values()))
    {
        let text = function.name.as_str();
        let is_event =
            text.len() > 2 && text[..2].eq_ignore_ascii_case("on") && !function.is_native;
        if is_event && !text.eq_ignore_ascii_case("OnInit") {
            events
                .entry(text.to_ascii_lowercase())
                .or_insert_with(|| function.params.clone());
        }
    }
    events.into_iter().collect()
}

/// Runs the machine in rounds: one without time, then rounds a second apart so waits end.
fn run_rounds(vm: &mut ScriptVm, host: &FakeHost, sim: &mut SimWorld) {
    for round in 0..6 {
        let dt = if round == 0 { 0.0 } else { 1.0 };
        let mut quests = QuestSeam::new(sim);
        vm.run_with_host(
            dt,
            &mut InstructionBudget::new(20_000),
            host,
            &mut quests,
            &mut NoSounds,
        );
    }
}

fn record_logs(report: &mut RunReport, captured: &Captured, script: &str) {
    for (level, message) in captured.drain() {
        let message = normalize(&message);
        if level == tracing::Level::ERROR {
            if let Some(reason) = message.strip_prefix("papyrus: the stack was ended: ") {
                report.killed.add(reason.to_owned(), script);
            } else {
                report.errors.add(message, script);
            }
        } else if level == tracing::Level::WARN
            && !message.starts_with("papyrus: the native function")
        {
            report.warnings.add(message, script);
        }
    }
}

fn run_one(
    report: &mut RunReport,
    sim: &mut SimWorld,
    captured: &Captured,
    folder: &Path,
    attachments: &HashMap<String, String>,
    name: &str,
    with_events: bool,
) {
    let mut kinds = Library::new(Box::new(folder_source(folder.to_path_buf())));
    let native = native_type(&mut kinds, name);
    let events = handled_events(&mut kinds, name);
    let parsed: Vec<PropertyInput> = match attachments.get(&name.to_ascii_lowercase()) {
        None => Vec::new(),
        Some(json) => parse_properties(json).unwrap_or_else(|error| {
            let text = error.to_string();
            let reason = text.split_once(": ").map_or(text.as_str(), |(_, r)| r);
            report.property_failures.add(normalize(reason), name);
            Vec::new()
        }),
    };
    let mut vm = ScriptVm::new(folder_source(folder.to_path_buf()), Box::new(FirstDraw));
    let host = FakeHost {
        player: Some(host_form("player", "Actor")),
        ..FakeHost::default()
    };
    let properties = resolve_properties(&mut vm, sim, &parsed);
    let form = host_form(&format!("dummy:{name}"), &native);
    vm.register_form(&host.player.clone().unwrap());
    if let Err(error) = vm.attach(&form, name, &properties) {
        report.attach_failures.add(root_cause(&error.cause), name);
        captured.drain();
        return;
    }
    report.attached += 1;
    run_rounds(&mut vm, &host, sim);
    if with_events {
        for (event, params) in &events {
            let args: Vec<Value> = params
                .iter()
                .map(|ty| event_argument(&mut vm, ty))
                .collect();
            vm.post_event(event, &form.identity, &args, crate::papyrus::Origin::Engine);
            run_rounds(&mut vm, &host, sim);
        }
    }
    let stats = vm.stats();
    report.instructions += stats.instructions_executed;
    report.deepest_stack = report
        .deepest_stack
        .max(vm.machine().diagnostics.deepest_stack);
    report.error_count += stats.errors;
    report.scripts_with_errors += u64::from(stats.errors > 0);
    for ((script, function, kind), count) in &vm.machine().diagnostics.occurrences {
        report.error_rows.push(ErrorRow {
            script: name.to_owned(),
            at: format!("{script}.{function}"),
            class: kind.label().to_owned(),
            count: *count,
        });
    }
    for (native, count) in &stats.unbound_natives {
        report.unbound.add_n(native.clone(), name, *count);
    }
    let diagnostics = &vm.machine().diagnostics;
    for ((script, function), count) in &diagnostics.bound_natives {
        report
            .bound
            .add_n(format!("{script}.{function}"), name, *count);
    }
    report.custom_handlers += diagnostics.listener_handlers.custom;
    report.remote_handlers += diagnostics.listener_handlers.remote;
    if stats.stacks_alive > 0 {
        report
            .still_alive
            .add(format!("{} stacks", stats.stacks_alive.min(3)), name);
    }
    record_logs(report, captured, name);
}

fn run_every_script(with_events: bool) -> RunReport {
    let folder = scripts_dir();
    let names = script_names(&folder);
    let attachments = first_attachments(&database());
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(captured.clone());
    let mut report = RunReport::default();
    let mut sim = installed_new_game_world();
    tracing::subscriber::with_default(subscriber, || {
        for name in &names {
            report.scripts += 1;
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                run_one(
                    &mut report,
                    &mut sim,
                    &captured,
                    &folder,
                    &attachments,
                    name,
                    with_events,
                );
            }));
            if outcome.is_err() {
                report.panics.push(name.clone());
                captured.drain();
            }
        }
    });
    report
}

fn print_run(report: &RunReport) {
    println!("scripts: {}", report.scripts);
    println!("attached: {}", report.attached);
    println!("instructions run: {}", report.instructions);
    println!("deepest stack: {} frames", report.deepest_stack);
    println!(
        "script errors: {} in {} scripts",
        report.error_count, report.scripts_with_errors
    );
    report
        .attach_failures
        .print("attach failures by reason", TOP);
    report
        .property_failures
        .print("property list parse failures (first row per script)", TOP);
    report
        .killed
        .print("stacks ended by an error, by reason", TOP);
    report
        .errors
        .print("logged script errors (stack continued)", 90);
    report.warnings.print("warnings", TOP);
    report.unbound.print("unbound natives called (calls)", 40);
    report
        .bound
        .print("bound natives called without failing (calls)", 60);
    println!(
        "listener handlers started: {} custom, {} remote",
        report.custom_handlers, report.remote_handlers
    );
    report
        .still_alive
        .print("scripts with stacks still alive after the rounds", 5);
    println!("panics: {} {:?}", report.panics.len(), report.panics);
}

/// Errors and distinct scripts by error class, the most errors first.
fn error_classes(report: &RunReport) -> Vec<(String, u64, usize)> {
    let mut classes: BTreeMap<&str, (u64, BTreeSet<&str>)> = BTreeMap::new();
    for row in &report.error_rows {
        let entry = classes.entry(&row.class).or_default();
        entry.0 += row.count;
        entry.1.insert(&row.script);
    }
    let mut table: Vec<(String, u64, usize)> = classes
        .into_iter()
        .map(|(class, (errors, scripts))| (class.to_owned(), errors, scripts.len()))
        .collect();
    table.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    table
}

/// Prints the class table and, when `OPENFO4_PAPYRUS_ERRORS_FILE` names a file, writes every
/// error row there by class: run script, where, count.
fn print_errors(report: &RunReport, title: &str) {
    let table = error_classes(report);
    println!("== error classes ({title}): {} classes", table.len());
    for (class, errors, scripts) in &table {
        println!("  {errors:>7} errors in {scripts:>5} scripts  {class}");
    }
    let Ok(path) = std::env::var("OPENFO4_PAPYRUS_ERRORS_FILE") else {
        return;
    };
    let mut rows: Vec<&ErrorRow> = report.error_rows.iter().collect();
    rows.sort_by(|a, b| (&a.class, &a.script, &a.at).cmp(&(&b.class, &b.script, &b.at)));
    let mut text = format!("# {title}\n");
    for row in rows {
        writeln!(
            text,
            "{}\t{}\t{}\t{}",
            row.class, row.script, row.at, row.count
        )
        .unwrap();
    }
    let path = format!("{path}.{}.tsv", title.replace(' ', "_"));
    fs::write(&path, text).unwrap();
    println!("every error row written to {path}");
}

// The error classes both runs measured (`ErrorKind::label`).
const NONE_CALL: &str = "Cannot call _() on a None object, aborting function call";
const NONE_ARRAY: &str = "Cannot access an element of a None array";
const NONE_PROPERTY: &str = "Cannot access property _ on a None object";
const NONE_STRUCT: &str = "Cannot access member _ of a None struct";
const NO_PROPERTY: &str = "The object has no property _";
const NO_FUNCTION: &str = "Unable to call _ - the object has no such function";
/// Natives that name a form the run does not hold: the run attaches each script alone to a
/// dummy form, so an alias script's own alias is no alias of the quest system, and registrations
/// for custom, remote and animation events with a None sender fail.
const NATIVE_FAILED: &str = "A native function failed";

/// Fails when the errors grew past what was measured: the totals, and each class (a class not
/// listed is a new one and fails).
fn assert_errors_within(report: &RunReport, errors: u64, scripts: u64, classes: &[(&str, u64)]) {
    assert!(
        report.error_count <= errors && report.scripts_with_errors <= scripts,
        "{} errors in {} scripts, measured at most {errors} in {scripts}",
        report.error_count,
        report.scripts_with_errors
    );
    for (class, count, _) in error_classes(report) {
        let pinned = classes
            .iter()
            .find(|(pinned, _)| *pinned == class)
            .map(|(_, count)| *count);
        assert!(
            pinned.is_some_and(|pinned| count <= pinned),
            "error class {class:?}: {count} errors, pinned {pinned:?}"
        );
    }
}

#[test]
#[ignore = "needs a converted installation with assets/scripts and data.db (OPENFO4_INSTALL_DIR)"]
fn every_installed_script_runs_on_init_without_panicking() {
    let report = run_every_script(false);
    print_run(&report);
    print_errors(&report, "on init");
    assert!(report.panics.is_empty(), "panics in {:?}", report.panics);
    assert_errors_within(
        &report,
        201,
        77,
        &[
            (NONE_CALL, 44),
            (NONE_ARRAY, 50),
            (NONE_PROPERTY, 44),
            (NONE_STRUCT, 14),
            (NATIVE_FAILED, 36),
            (NO_PROPERTY, 11),
            (NO_FUNCTION, 2),
        ],
    );
}

#[test]
#[ignore = "needs a converted installation with assets/scripts and data.db (OPENFO4_INSTALL_DIR)"]
fn every_installed_script_runs_its_events_without_panicking() {
    let report = run_every_script(true);
    print_run(&report);
    print_errors(&report, "events");
    assert!(report.panics.is_empty(), "panics in {:?}", report.panics);
    assert_errors_within(
        &report,
        14_789,
        1_251,
        &[
            (NONE_CALL, 10_869),
            (NONE_ARRAY, 1_518),
            (NONE_PROPERTY, 687),
            (NO_FUNCTION, 240),
            (NONE_STRUCT, 201),
            (NO_PROPERTY, 195),
            (NATIVE_FAILED, 934),
            ("Array index N is out of range for N elements", 136),
            ("Divide by zero", 8),
            ("Cannot change the state of a form without a script", 1),
        ],
    );
}
