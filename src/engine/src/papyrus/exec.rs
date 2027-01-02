//! The interpreter: executes one instruction of the top frame of a stack. Calls push frames on
//! the stack instead of recursing, so scripts cannot overflow the Rust stack.
//!
//! Errors follow the game: they are logged and the instruction yields the default of its
//! destination, then the script continues.
//!
//! ASSUMED: only reading or writing something that cannot exist (an unresolved identifier, a
//! member variable without an instance) ends the stack; the documentation names no error that does.

use std::rc::Rc;

use super::class::{FunctionDef, PropertyDef, ScriptClass};
use super::code::{Arith, Comparison, Dest, Instr, Operand, Place, Search};
use super::events::Delivery;
use super::machine::{ErrorKind, Machine};
use super::name::Name;
use super::native_arg_trace::CallSummary;
use super::natives::{CallRequest, CallTarget, NativeCall, NativeOutcome};
use super::object::{FormHandle, Instance, InstanceId};
use super::scheduler::{Fatal, Frame, LatentToken, RunContext, Stack, StackState, Step};
use super::types::TypeRef;
use super::value::{self, ArrayRef, ObjectValue, StructRef, Value};

/// The documented size limit of arrays created by scripts.
const MAX_SCRIPT_ARRAY_LENGTH: usize = 128;

/// The frames one stack may hold; a call beyond it ends the stack. A safety limit against
/// unbounded recursion, not game behaviour: the deepest stack of the game's own scripts in the
/// real-data run of every handled event holds 8 frames (`OnInit` alone 4), so the limit leaves
/// 64 times that while a runaway recursion stops before its frames cost noticeable memory.
const MAX_CALL_DEPTH: usize = 512;

/// The longest string a concatenation may produce, in bytes. A safety limit against a script
/// doubling a string until memory runs out, not game behaviour: the longest string constant of the
/// game's 10,342 compiled scripts holds 2,526 bytes, so joining a full array (128 elements) of
/// such strings stays below 330,000 bytes, a third of the limit.
const MAX_STRING_BYTES: usize = 1024 * 1024;

type StepResult = Result<Step, Fatal>;

/// A callee: the function and the instance whose lock and variables it uses.
pub(crate) struct Callee {
    pub function: Rc<FunctionDef>,
    pub instance: Option<InstanceId>,
    pub self_value: Value,
}

/// A resolved property with the instance its accessors run in and their `self`.
struct PropertyTarget {
    property: Rc<PropertyDef>,
    instance: Option<InstanceId>,
    self_value: Value,
}

impl PropertyTarget {
    fn callee(self, accessor: Rc<FunctionDef>) -> Callee {
        Callee {
            function: accessor,
            instance: self.instance,
            self_value: self.self_value,
        }
    }
}

/// The arguments of a call cast to the parameter types, and a message for each that fell back
/// to the default value of its type.
pub(crate) struct CastArguments {
    pub values: Vec<Value>,
    pub mismatches: Vec<String>,
}

impl Machine {
    pub(crate) fn step(&mut self, stack: &mut Stack, context: &mut RunContext<'_>) -> StepResult {
        let frame = stack.frames.last_mut().expect("a frame to step");
        let function = Rc::clone(&frame.function);
        let here = frame.pc;
        let Some(instruction) = function.code.get(here) else {
            Self::return_from_frame(stack, function.return_type.default_value());
            return Ok(Step::Continue);
        };
        frame.pc = here + 1;
        self.execute(stack, instruction, context)
    }

    fn execute(
        &mut self,
        stack: &mut Stack,
        instruction: &Instr,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        match instruction {
            Instr::Nop => {}
            Instr::Arith { op, dest, a, b } => {
                let (a, b) = (self.read(stack, a)?, self.read(stack, b)?);
                let result = self.arith(stack, *op, &a, &b);
                self.write(stack, dest, result)?;
            }
            Instr::Not { dest, src } => {
                let value = Value::Bool(!self.read(stack, src)?.is_truthy());
                self.write(stack, dest, value)?;
            }
            Instr::INeg { dest, src } => {
                let value = Value::Int(value::to_int(&self.read(stack, src)?).wrapping_neg());
                self.write(stack, dest, value)?;
            }
            Instr::FNeg { dest, src } => {
                let value = Value::Float(-value::to_float(&self.read(stack, src)?));
                self.write(stack, dest, value)?;
            }
            Instr::Assign { dest, src } => {
                let value = self.read(stack, src)?;
                self.write(stack, dest, value)?;
            }
            Instr::Cast { dest, src } => {
                let value = self.read(stack, src)?;
                let cast = value::cast(&value, &dest.ty, &mut self.objects());
                self.write(stack, dest, cast)?;
            }
            Instr::Compare { op, dest, a, b } => {
                let (a, b) = (self.read(stack, a)?, self.read(stack, b)?);
                let ordering = value::compare(&a, &b);
                let result = match op {
                    Comparison::Eq => value::equals(&a, &b),
                    Comparison::Lt => ordering.is_some_and(std::cmp::Ordering::is_lt),
                    Comparison::Lte => ordering.is_some_and(std::cmp::Ordering::is_le),
                    Comparison::Gt => ordering.is_some_and(std::cmp::Ordering::is_gt),
                    Comparison::Gte => ordering.is_some_and(std::cmp::Ordering::is_ge),
                };
                self.write(stack, dest, Value::Bool(result))?;
            }
            Instr::Jump { target } => Self::jump(stack, *target),
            Instr::JumpIf {
                condition,
                when,
                target,
            } => {
                if self.read(stack, condition)?.is_truthy() == *when {
                    Self::jump(stack, *target);
                }
            }
            Instr::CallMethod {
                function,
                object,
                dest,
                args,
            } => {
                let object = self.read(stack, object)?;
                let args = self.read_all(stack, args)?;
                return self.call_method(stack, function, &object, args, dest, context);
            }
            Instr::CallParent {
                function,
                dest,
                args,
            } => {
                let args = self.read_all(stack, args)?;
                return self.call_parent(stack, function, args, dest, context);
            }
            Instr::CallStatic {
                script,
                function,
                dest,
                args,
            } => {
                let args = self.read_all(stack, args)?;
                return self.call_static(stack, script, function, args, dest, context);
            }
            Instr::Return { value } => {
                let value = self.read(stack, value)?;
                Self::return_from_frame(stack, value);
            }
            Instr::StrCat { dest, a, b } => {
                let (a, b) = (self.read(stack, a)?, self.read(stack, b)?);
                let text = self.concatenate(stack, &a, &b);
                self.write(stack, dest, text)?;
            }
            Instr::PropGet {
                property,
                object,
                dest,
            } => {
                let object = self.read(stack, object)?;
                return self.property_get(stack, property, &object, dest, context);
            }
            Instr::PropSet {
                property,
                object,
                value,
            } => {
                let object = self.read(stack, object)?;
                let value = self.read(stack, value)?;
                return self.property_set(stack, property, &object, value, context);
            }
            Instr::ArrayCreate { dest, length } => {
                let length = self.read(stack, length)?;
                let array = self.create_array(stack, &dest.ty, value::to_int(&length));
                self.write(stack, dest, array)?;
            }
            Instr::ArrayLength { dest, array } => {
                let length = match self.array(stack, array)? {
                    Some(array) => Value::Int(array.len() as i32),
                    None => Value::Int(0),
                };
                self.write(stack, dest, length)?;
            }
            Instr::ArrayGet { dest, array, index } => {
                let element = self.array_get(stack, array, index)?;
                let element = element.unwrap_or_else(|| dest.ty.default_value());
                self.write(stack, dest, element)?;
            }
            Instr::ArraySet {
                array,
                index,
                value,
            } => self.array_set(stack, array, index, value)?,
            Instr::ArrayFind {
                search,
                array,
                dest,
                element,
                start,
            } => {
                let element = self.read(stack, element)?;
                let found = self.array_find(stack, *search, array, start, |item| {
                    value::equals(item, &element)
                })?;
                self.write(stack, dest, Value::Int(found))?;
            }
            Instr::ArrayFindStruct {
                search,
                array,
                dest,
                member,
                value,
                start,
            } => {
                let wanted = self.read(stack, value)?;
                let found = self.array_find(stack, *search, array, start, |item| {
                    let Value::Struct(structure) = item else {
                        return false;
                    };
                    structure
                        .member(member)
                        .is_some_and(|value| value::equals(&value, &wanted))
                })?;
                self.write(stack, dest, Value::Int(found))?;
            }
            Instr::Is { dest, src, target } => {
                let value = self.read(stack, src)?;
                let is = value::is_type(&value, target, &mut self.objects());
                self.write(stack, dest, Value::Bool(is))?;
            }
            Instr::StructCreate { dest } => {
                let created = self.create_struct(stack, &dest.ty);
                self.write(stack, dest, created)?;
            }
            Instr::StructGet {
                dest,
                structure,
                member,
            } => {
                let value = self.struct_get(stack, structure, member)?;
                let value = value.unwrap_or_else(|| dest.ty.default_value());
                self.write(stack, dest, value)?;
            }
            Instr::StructSet {
                structure,
                member,
                value,
            } => self.struct_set(stack, structure, member, value)?,
            Instr::ArrayAdd {
                array,
                element,
                count,
            } => self.array_add(stack, array, element, count)?,
            Instr::ArrayInsert {
                array,
                element,
                index,
            } => self.array_insert(stack, array, element, index)?,
            // ASSUMED: removing the last element of an empty array does nothing and logs nothing.
            Instr::ArrayRemoveLast { array } => {
                if let Some(array) = self.array(stack, array)? {
                    array.borrow_mut().items.pop();
                }
            }
            Instr::ArrayRemove {
                array,
                index,
                count,
            } => self.array_remove(stack, array, index, count)?,
            Instr::ArrayClear { array } => {
                if let Some(array) = self.array(stack, array)? {
                    array.borrow_mut().items.clear();
                }
            }
        }
        Ok(Step::Continue)
    }

    // Operands

    fn read(&self, stack: &Stack, operand: &Operand) -> Result<Value, Fatal> {
        let frame = stack.frames.last().expect("a frame to read from");
        match operand {
            Operand::Local(index) => Ok(frame.locals[*index].clone()),
            Operand::Member(slot) => {
                let instance = self.frame_instance(frame)?;
                instance
                    .variables
                    .get(*slot)
                    .cloned()
                    .ok_or_else(|| Fatal(format!("the instance has no variable {slot}")))
            }
            Operand::SelfRef => Ok(frame.self_value.clone()),
            Operand::State => Ok(Value::Str(self.frame_state(frame).shared_text())),
            Operand::Const(value) => Ok(value.clone()),
            Operand::Unresolved(name) => Err(unresolved(name)),
        }
    }

    fn read_all(&self, stack: &Stack, operands: &[Operand]) -> Result<Vec<Value>, Fatal> {
        operands.iter().map(|op| self.read(stack, op)).collect()
    }

    pub(crate) fn write(
        &mut self,
        stack: &mut Stack,
        dest: &Dest,
        value: Value,
    ) -> Result<(), Fatal> {
        let frame = stack.frames.last_mut().expect("a frame to write to");
        match &dest.place {
            Place::Local(index) => frame.locals[*index] = value,
            Place::Member(slot) => {
                let id = frame
                    .instance
                    .ok_or_else(|| Fatal("a member variable written without an instance".into()))?;
                let variable = self
                    .world
                    .instances
                    .get_mut(id)
                    .and_then(|instance| instance.variables.get_mut(*slot))
                    .ok_or_else(|| Fatal(format!("the instance has no variable {slot}")))?;
                *variable = value;
            }
            Place::State => {
                let state = Name::new(&value::display(&value, &self.world));
                let id = frame.instance;
                if let Some(instance) = id.and_then(|id| self.world.instances.get_mut(id)) {
                    instance.state = state;
                } else {
                    self.report(
                        stack,
                        ErrorKind::StateWithoutScript,
                        "Cannot change the state of a form without a script",
                    );
                }
            }
            Place::Discard => {}
            Place::Unresolved(name) => return Err(unresolved(name)),
        }
        Ok(())
    }

    /// The state of the running instance. ASSUMED: a function running without an instance (a
    /// function of a native type called on a form without a script) sees the default state.
    fn frame_state(&self, frame: &Frame) -> Name {
        frame
            .instance
            .and_then(|id| self.world.instances.get(id))
            .map_or_else(|| Name::new(""), |instance| instance.state.clone())
    }

    fn frame_instance(&self, frame: &Frame) -> Result<&Instance, Fatal> {
        frame
            .instance
            .and_then(|id| self.world.instances.get(id))
            .ok_or_else(|| Fatal("a member variable read without an instance".into()))
    }

    fn jump(stack: &mut Stack, target: usize) {
        if let Some(frame) = stack.frames.last_mut() {
            frame.pc = target;
        }
    }

    // Arithmetic

    /// ASSUMED: integer arithmetic wraps; division and modulo by zero log an error and yield 0.
    fn arith(&mut self, stack: &Stack, op: Arith, a: &Value, b: &Value) -> Value {
        let (ia, ib) = (value::to_int(a), value::to_int(b));
        let (fa, fb) = (value::to_float(a), value::to_float(b));
        let divide_by_zero = match op {
            Arith::IDiv | Arith::IMod => ib == 0,
            Arith::FDiv => fb == 0.0,
            _ => false,
        };
        if divide_by_zero {
            self.report(stack, ErrorKind::DivideByZero, "Divide by zero");
            return if op == Arith::FDiv {
                Value::Float(0.0)
            } else {
                Value::Int(0)
            };
        }
        match op {
            Arith::IAdd => Value::Int(ia.wrapping_add(ib)),
            Arith::ISub => Value::Int(ia.wrapping_sub(ib)),
            Arith::IMul => Value::Int(ia.wrapping_mul(ib)),
            Arith::IDiv => Value::Int(ia.wrapping_div(ib)),
            Arith::IMod => Value::Int(ia.wrapping_rem(ib)),
            Arith::FAdd => Value::Float(fa + fb),
            Arith::FSub => Value::Float(fa - fb),
            Arith::FMul => Value::Float(fa * fb),
            Arith::FDiv => Value::Float(fa / fb),
        }
    }

    // Calls

    fn call_method(
        &mut self,
        stack: &mut Stack,
        name: &Name,
        object: &Value,
        args: Vec<Value>,
        dest: &Dest,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        let Value::Object(object) = object else {
            return self.fail_call(
                stack,
                dest,
                ErrorKind::CallOnNone,
                &format!("Cannot call {name}() on a None object, aborting function call"),
            );
        };
        let Some(callee) = self.resolve_method(*object, name) else {
            return self.fail_call(stack, dest, ErrorKind::NoSuchFunction, &no_function(name));
        };
        self.call(stack, callee, args, dest, context)
    }

    /// `Parent.Function()`: resolved in the parent of the script that declares the running
    /// function, in the state the instance is in.
    fn call_parent(
        &mut self,
        stack: &mut Stack,
        name: &Name,
        args: Vec<Value>,
        dest: &Dest,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        let frame = stack.frames.last().expect("a calling frame");
        let state = self.frame_state(frame);
        let found = frame
            .function
            .parent
            .as_deref()
            .and_then(|parent| parent.function(&state, name))
            .cloned();
        let Some(found) = found else {
            return self.fail_call(
                stack,
                dest,
                ErrorKind::NoSuchParentFunction,
                &format!("Unable to call parent function {name} - it does not exist"),
            );
        };
        let callee = Callee {
            function: found,
            instance: frame.instance,
            self_value: frame.self_value.clone(),
        };
        self.call(stack, callee, args, dest, context)
    }

    /// A global function, scripted or native; it runs without an instance.
    fn call_static(
        &mut self,
        stack: &mut Stack,
        script: &Name,
        name: &Name,
        args: Vec<Value>,
        dest: &Dest,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        let Some(callee) = self.global_callee(script, name) else {
            return self.fail_call(
                stack,
                dest,
                ErrorKind::NoSuchGlobalFunction,
                &no_global_function(script, name),
            );
        };
        self.call(stack, callee, args, dest, context)
    }

    fn global_callee(&mut self, script: &Name, name: &Name) -> Option<Callee> {
        let function = self
            .library
            .class(script)
            .ok()?
            .default_functions
            .get(name)
            .cloned()?;
        Some(Callee {
            function,
            instance: None,
            self_value: Value::None,
        })
    }

    /// `CallFunction`, `CallGlobalFunction` and their `NoWait` forms: the function by name, its
    /// arguments the elements of a `Var[]` (None for none). The waiting form calls it on this
    /// stack and yields its result; the other starts it on a stack of its own and yields None.
    ///
    /// ASSUMED: the elements are cast to the parameter types; a function that does not exist or
    /// takes another number of arguments logs an error and the call yields None, as does a native
    /// function called without waiting, which this machine cannot start on a stack of its own.
    fn call_by_name(
        &mut self,
        stack: &mut Stack,
        request: &CallRequest,
        dest: &Dest,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        let callee = match &request.target {
            CallTarget::Method { object, function } => self
                .resolve_method(*object, function)
                .ok_or_else(|| (ErrorKind::NoSuchFunction, no_function(function))),
            CallTarget::Global { script, function } => {
                self.global_callee(script, function).ok_or_else(|| {
                    (
                        ErrorKind::NoSuchGlobalFunction,
                        no_global_function(script, function),
                    )
                })
            }
        };
        let callee = match callee {
            Ok(callee) => callee,
            Err((kind, message)) => return self.fail_call(stack, dest, kind, &message),
        };
        let args = match &request.args {
            Value::Array(array) => array.borrow().items.clone(),
            _ => Vec::new(),
        };
        let CastArguments { values, mismatches } =
            match self.cast_arguments(&callee.function, &args) {
                Ok(cast) => cast,
                Err(message) => {
                    return self.fail_call(stack, dest, ErrorKind::WrongArgumentCount, &message);
                }
            };
        for mismatch in &mismatches {
            self.report(stack, ErrorKind::ArgumentTypeMismatch, mismatch);
        }
        if request.wait {
            return self.call(stack, callee, values, dest, context);
        }
        if callee.function.is_native {
            let message = format!(
                "Cannot start the native function {}.{} without waiting",
                callee.function.script, callee.function.name
            );
            return self.fail_call(stack, dest, ErrorKind::NativeFailed, &message);
        }
        let start = self.in_start_set(stack);
        self.spawn_call(callee, values, start);
        self.write(stack, dest, Value::None)?;
        Ok(Step::Continue)
    }

    /// `args` cast to the parameter types of `function`; the error message when their number
    /// does not match.
    ///
    /// ASSUMED: an argument that is not None and casts to the default value of its parameter
    /// type (`"abc"` to an `Int`, an object that is not of the type) is a mismatch; the call
    /// goes on with the default. A `0` or `0.5` to an `Int` counts too, as it casts to 0.
    pub(crate) fn cast_arguments(
        &mut self,
        function: &FunctionDef,
        args: &[Value],
    ) -> Result<CastArguments, String> {
        if args.len() != function.params.len() {
            return Err(wrong_argument_count(function, args.len()));
        }
        let mut objects = self.objects();
        let mut mismatches = Vec::new();
        let values = args
            .iter()
            .zip(&function.params)
            .enumerate()
            .map(|(index, (arg, ty))| {
                let cast = value::cast(arg, ty, &mut objects);
                if !matches!(arg, Value::None) && cast != *arg && cast == ty.default_value() {
                    mismatches.push(format!(
                        "Argument {} of {}.{} cannot be cast to {ty}",
                        index + 1,
                        function.script,
                        function.name
                    ));
                }
                cast
            })
            .collect();
        Ok(CastArguments { values, mismatches })
    }

    /// Resolves a method on an object: through the instance it is seen through, then through
    /// the instances attached to its form in attachment order, then through the native type of
    /// the form. Within a class the current state comes before the default state.
    ///
    /// ASSUMED: an object value that is not seen through a script (a property filled from the
    /// attachment data, a form a native returned) still reaches the functions of the scripts
    /// attached to the form. A form the host never reported reaches the functions of the type a
    /// property declares for it, scripted ones included (a `Quest` property answers the scripted
    /// `GetStageDone` of `Quest.pex`); they run without an instance like those of a native type.
    fn resolve_method(&mut self, object: ObjectValue, name: &Name) -> Option<Callee> {
        let world = &self.world;
        let in_instance = |id: InstanceId| {
            let instance = world.instances.get(id)?;
            let function = instance.class.function(&instance.state, name)?;
            Some(Callee {
                function: Rc::clone(function),
                instance: Some(id),
                self_value: Value::Object(ObjectValue {
                    form: object.form,
                    instance: Some(id),
                }),
            })
        };
        let form = world.forms.get(object.form);
        if let Some(callee) = object
            .instance
            .and_then(in_instance)
            .or_else(|| form.attached.iter().copied().find_map(in_instance))
        {
            return Some(callee);
        }
        let function = Rc::clone(self.known_class(object.form)?.default_functions.get(name)?);
        Some(Callee {
            function,
            instance: None,
            self_value: Value::Object(object.without_instance()),
        })
    }

    /// The class of the known type of a form, whose chain declares the functions and properties
    /// every form of that type has, scripted or native.
    fn known_class(&mut self, form: FormHandle) -> Option<Rc<ScriptClass>> {
        let known_type = self.world.forms.get(form).known_type()?.clone();
        self.library.class(&known_type).ok()
    }

    fn call(
        &mut self,
        stack: &mut Stack,
        callee: Callee,
        args: Vec<Value>,
        dest: &Dest,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        let function = &callee.function;
        // The compiler writes the declared defaults of omitted trailing arguments into the call;
        // a compiled function keeps no defaults, so a call with too few arguments cannot be
        // completed here and is refused like one with too many.
        if args.len() != function.params.len() {
            let message = wrong_argument_count(function, args.len());
            return self.fail_call(stack, dest, ErrorKind::WrongArgumentCount, &message);
        }
        if function.is_native {
            return self.call_native(stack, &callee, &args, dest, context);
        }
        if stack.frames.len() >= MAX_CALL_DEPTH {
            return Err(Fatal(format!(
                "the call depth limit of {MAX_CALL_DEPTH} frames was reached"
            )));
        }
        Self::await_result(stack, dest);
        stack.frames.push(Frame::script(
            callee.function,
            callee.instance,
            callee.self_value,
            args,
        ));
        let diagnostics = &mut self.diagnostics;
        diagnostics.deepest_stack = diagnostics.deepest_stack.max(stack.frames.len());
        Ok(Step::Continue)
    }

    /// Logs a native call with the script function making it and the form its script is on: at
    /// debug level when the native is bound, else at warn level only, marked unbound. Only with
    /// `OPENFO4_PAPYRUS_TRACE_CALLS`; the lines carry the log's own timestamp.
    fn trace_native_call(&self, stack: &Stack, native: &FunctionDef, bound: bool) {
        let (caller, host) = self.caller_and_host(stack);
        if bound {
            tracing::debug!(
                target: super::LOG_TARGET,
                "call {caller} on {host} -> native {}.{}",
                native.script,
                native.name
            );
        } else {
            tracing::warn!(
                target: super::LOG_TARGET,
                "call {caller} on {host} -> UNBOUND native {}.{}",
                native.script,
                native.name
            );
        }
    }

    /// The function making the call as `Script.Function` and the key of the form its script is
    /// on, `?` when no function is running and `-` when the script is on no form.
    fn caller_and_host(&self, stack: &Stack) -> (String, String) {
        stack.frames.last().map_or_else(
            || (String::from("?"), String::from("?")),
            |frame| {
                let host = match &frame.self_value {
                    Value::Object(object) => self.form_key(*object),
                    _ => String::from("-"),
                };
                (frame.function.qualified_name(), host)
            },
        )
    }

    fn form_key(&self, object: ObjectValue) -> String {
        self.world.forms.get(object.form).identity.key.clone()
    }

    /// Logs the arguments of a watched native call (`natives` of `OPENFO4_DIAG`).
    fn trace_native_arguments(&self, stack: &Stack, callee: &Callee, args: &[Value], bound: bool) {
        let Some(_) = self
            .arg_trace
            .as_ref()
            .filter(|trace| trace.watches(&callee.function))
        else {
            return;
        };
        let (caller, host) = self.caller_and_host(stack);
        let line = super::native_arg_trace::NativeArgTrace::line(
            &CallSummary {
                native: &callee.function,
                bound,
                caller: &caller,
                host: &host,
                self_value: &callee.self_value,
                args,
            },
            &|object| self.form_key(object),
        );
        crate::diag::emit_event(crate::diag::Channel::Natives, &line);
    }
    fn call_native(
        &mut self,
        stack: &mut Stack,
        callee: &Callee,
        args: &[Value],
        dest: &Dest,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        let function = &callee.function;
        let native = self.natives.get(&function.script, &function.name);
        if self.trace_calls {
            self.trace_native_call(stack, function, native.is_some());
        }
        self.trace_native_arguments(stack, callee, args, native.is_some());
        let Some(native) = native else {
            self.record_unbound(&function.script, &function.name);
            self.write(stack, dest, function.return_type.default_value())?;
            return Ok(Step::Continue);
        };
        let mut posts = Vec::new();
        let mut call = NativeCall {
            self_value: callee.self_value.clone(),
            caller: &stack
                .frames
                .last()
                .expect("a calling frame")
                .function
                .script,
            args,
            calling_function: stack.frames.last().map(|frame| &*frame.function),
            world: &mut self.world,
            host: context.host,
            quests: &mut *context.quests,
            sounds: &mut *context.sounds,
            effects: context.effects,
            posts: &mut posts,
            random: self.random.as_mut(),
            latent_token: LatentToken(self.next_latent),
        };
        let outcome = native(&mut call);
        let start = self.in_start_set(stack);
        for (instance, delivery) in posts {
            self.post_to_instance(instance, Delivery { start, ..delivery });
        }
        #[cfg(test)]
        if outcome.is_ok() {
            *self
                .diagnostics
                .bound_natives
                .entry((function.script.clone(), function.name.clone()))
                .or_insert(0) += 1;
        }
        match outcome {
            Ok(NativeOutcome::Return(value)) => {
                self.write(stack, dest, value)?;
                Ok(Step::Continue)
            }
            Ok(NativeOutcome::Wait { seconds }) => {
                Self::await_result(stack, dest);
                Ok(Step::Suspend(StackState::Sleeping { remaining: seconds }))
            }
            Ok(NativeOutcome::Call(request)) => self.call_by_name(stack, &request, dest, context),
            Ok(NativeOutcome::Host(token)) => {
                self.next_latent += 1;
                Self::await_result(stack, dest);
                Ok(Step::Suspend(StackState::WaitingForHost(token)))
            }
            Err(error) => {
                let message = format!("{}.{}: {error}", function.script, function.name);
                let default = function.return_type.default_value();
                self.report(stack, ErrorKind::NativeFailed, &message);
                self.write(stack, dest, default)?;
                Ok(Step::Continue)
            }
        }
    }

    fn await_result(stack: &mut Stack, dest: &Dest) {
        let caller = stack.frames.last_mut().expect("a calling frame");
        caller.result_dest = Some(dest.clone());
    }

    /// Logs a failed call and gives its destination the default of its type.
    fn fail_call(
        &mut self,
        stack: &mut Stack,
        dest: &Dest,
        kind: ErrorKind,
        message: &str,
    ) -> StepResult {
        self.report(stack, kind, message);
        self.write(stack, dest, dest.ty.default_value())?;
        Ok(Step::Continue)
    }

    // Properties

    /// Reads a property by calling its getter, generated for auto properties.
    ///
    /// UNVERIFIED (recalled, not checked against the page): "Threading Notes (Papyrus)" treats
    /// accessing a property of another script as a function call on it, so the caller waits for
    /// that object's lock like for any call; auto properties are no exception.
    fn property_get(
        &mut self,
        stack: &mut Stack,
        name: &Name,
        object: &Value,
        dest: &Dest,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        let Some(target) = self.resolve_property(stack, name, object, dest)? else {
            return Ok(Step::Continue);
        };
        let Some(getter) = target.property.getter.clone() else {
            return self.fail_call(
                stack,
                dest,
                ErrorKind::PropertyNotReadable,
                &format!("Property {name} cannot be read"),
            );
        };
        self.call(stack, target.callee(getter), Vec::new(), dest, context)
    }

    /// Writes a property by calling its setter, generated for writable auto properties.
    fn property_set(
        &mut self,
        stack: &mut Stack,
        name: &Name,
        object: &Value,
        value: Value,
        context: &mut RunContext<'_>,
    ) -> StepResult {
        let discard = Dest {
            place: Place::Discard,
            ty: TypeRef::None,
        };
        let Some(target) = self.resolve_property(stack, name, object, &discard)? else {
            return Ok(Step::Continue);
        };
        let Some(setter) = target.property.setter.clone() else {
            self.report(
                stack,
                ErrorKind::PropertyReadOnly,
                &format!("Property {name} is read-only"),
            );
            return Ok(Step::Continue);
        };
        self.call(stack, target.callee(setter), vec![value], &discard, context)
    }

    /// A property of an object, looked up like a method: through the instances of the form, then
    /// the chain of its known type. On failure the error is logged and `dest` holds its default.
    fn resolve_property(
        &mut self,
        stack: &mut Stack,
        name: &Name,
        object: &Value,
        dest: &Dest,
    ) -> Result<Option<PropertyTarget>, Fatal> {
        let Value::Object(object) = object else {
            self.fail_call(
                stack,
                dest,
                ErrorKind::PropertyOnNone,
                &format!("Cannot access property {name} on a None object"),
            )?;
            return Ok(None);
        };
        let form = self.world.forms.get(object.form);
        let in_instance = object
            .instance
            .into_iter()
            .chain(form.attached.iter().copied())
            .find_map(|id| {
                let property = self.world.instances.get(id)?.class.property(name)?;
                Some(PropertyTarget {
                    property: Rc::clone(property),
                    instance: Some(id),
                    self_value: self.instance_object(id),
                })
            });
        let found = in_instance.or_else(|| {
            let property = Rc::clone(self.known_class(object.form)?.property(name)?);
            Some(PropertyTarget {
                property,
                instance: None,
                self_value: Value::Object(object.without_instance()),
            })
        });
        if found.is_none() {
            self.fail_call(
                stack,
                dest,
                ErrorKind::NoSuchProperty,
                &format!("The object has no property {name}"),
            )?;
        }
        Ok(found)
    }

    // Arrays

    /// The array an operand holds; logs an error and yields `None` when it holds None.
    fn array(&mut self, stack: &Stack, operand: &Operand) -> Result<Option<ArrayRef>, Fatal> {
        let Value::Array(array) = self.read(stack, operand)? else {
            self.report(
                stack,
                ErrorKind::ElementOfNoneArray,
                "Cannot access an element of a None array",
            );
            return Ok(None);
        };
        Ok(Some(array))
    }

    /// ASSUMED: a length outside `0..=128` logs an error and creates no array (None).
    fn create_array(&mut self, stack: &Stack, ty: &TypeRef, length: i32) -> Value {
        let TypeRef::Array(element) = ty else {
            self.report(
                stack,
                ErrorKind::NotAnArray,
                "array_create writes to a variable that is not an array",
            );
            return Value::None;
        };
        let Some(length) = usize::try_from(length)
            .ok()
            .filter(|&length| length <= MAX_SCRIPT_ARRAY_LENGTH)
        else {
            self.report(
                stack,
                ErrorKind::ArrayCreateLength,
                &format!("Cannot create an array of {length} elements, the limit is {MAX_SCRIPT_ARRAY_LENGTH}"),
            );
            return Value::None;
        };
        let items = vec![element.default_value(); length];
        Value::Array(ArrayRef::new((**element).clone(), items))
    }

    /// The element at an index; `None` (after logging) when the array is None or the index is
    /// out of range.
    fn array_get(
        &mut self,
        stack: &Stack,
        array: &Operand,
        index: &Operand,
    ) -> Result<Option<Value>, Fatal> {
        let index = value::to_int(&self.read(stack, index)?);
        let Some(array) = self.array(stack, array)? else {
            return Ok(None);
        };
        let element = usize::try_from(index)
            .ok()
            .and_then(|i| array.borrow().items.get(i).cloned());
        if element.is_none() {
            self.report_index(stack, index, array.len());
        }
        Ok(element)
    }

    fn array_set(
        &mut self,
        stack: &Stack,
        array: &Operand,
        index: &Operand,
        value: &Operand,
    ) -> Result<(), Fatal> {
        let index = value::to_int(&self.read(stack, index)?);
        let value = self.read(stack, value)?;
        let Some(array) = self.array(stack, array)? else {
            return Ok(());
        };
        let length = array.len();
        match usize::try_from(index).ok().filter(|&i| i < length) {
            Some(i) => array.borrow_mut().items[i] = value,
            None => self.report_index(stack, index, length),
        }
        Ok(())
    }

    /// `Find` and `RFind`: the index of the first match from `start` in search direction, or -1.
    ///
    /// ASSUMED: a negative start means index 0 forward and the last element in reverse; a start
    /// past the end finds nothing forward and starts at the last element in reverse.
    fn array_find(
        &mut self,
        stack: &Stack,
        search: Search,
        array: &Operand,
        start: &Operand,
        matches: impl Fn(&Value) -> bool,
    ) -> Result<i32, Fatal> {
        let start = value::to_int(&self.read(stack, start)?);
        let Some(array) = self.array(stack, array)? else {
            return Ok(-1);
        };
        let items = &array.borrow().items;
        let found = match search {
            Search::Forward => {
                let from = usize::try_from(start).unwrap_or(0);
                items
                    .iter()
                    .enumerate()
                    .skip(from)
                    .find(|(_, v)| matches(v))
            }
            Search::Reverse => {
                let last = items.len().saturating_sub(1);
                let from = usize::try_from(start).map_or(last, |s| s.min(last));
                items
                    .iter()
                    .enumerate()
                    .take(from + 1)
                    .rev()
                    .find(|(_, v)| matches(v))
            }
        };
        Ok(found.map_or(-1, |(index, _)| index as i32))
    }

    /// `Add(element, count = 1)`.
    ///
    /// ASSUMED: a count below 1, or a result longer than 128 elements, logs an error and adds
    /// nothing.
    fn array_add(
        &mut self,
        stack: &Stack,
        array: &Operand,
        element: &Operand,
        count: &Operand,
    ) -> Result<(), Fatal> {
        let element = self.read(stack, element)?;
        let count = value::to_int(&self.read(stack, count)?);
        let Some(array) = self.array(stack, array)? else {
            return Ok(());
        };
        let length = array.len();
        let Some(count) = usize::try_from(count).ok().filter(|&c| c >= 1) else {
            self.report(
                stack,
                ErrorKind::ArrayCountInvalid,
                &format!("Cannot add {count} elements to an array"),
            );
            return Ok(());
        };
        if length + count > MAX_SCRIPT_ARRAY_LENGTH {
            self.report_full(stack);
            return Ok(());
        }
        array
            .borrow_mut()
            .items
            .extend(std::iter::repeat_n(element, count));
        Ok(())
    }

    /// `Insert(element, index)`; the index may be the length (append). ASSUMED: like `Add`,
    /// never past 128 elements.
    fn array_insert(
        &mut self,
        stack: &Stack,
        array: &Operand,
        element: &Operand,
        index: &Operand,
    ) -> Result<(), Fatal> {
        let element = self.read(stack, element)?;
        let index = value::to_int(&self.read(stack, index)?);
        let Some(array) = self.array(stack, array)? else {
            return Ok(());
        };
        let length = array.len();
        let Some(at) = usize::try_from(index).ok().filter(|&i| i <= length) else {
            self.report_index(stack, index, length);
            return Ok(());
        };
        if length >= MAX_SCRIPT_ARRAY_LENGTH {
            self.report_full(stack);
            return Ok(());
        }
        array.borrow_mut().items.insert(at, element);
        Ok(())
    }

    /// `Remove(index, count = 1)`. ASSUMED: a count reaching past the end removes up to the end;
    /// a count below 1 logs an error and removes nothing.
    fn array_remove(
        &mut self,
        stack: &Stack,
        array: &Operand,
        index: &Operand,
        count: &Operand,
    ) -> Result<(), Fatal> {
        let index = value::to_int(&self.read(stack, index)?);
        let count = value::to_int(&self.read(stack, count)?);
        let Some(array) = self.array(stack, array)? else {
            return Ok(());
        };
        let length = array.len();
        let Some(at) = usize::try_from(index).ok().filter(|&i| i < length) else {
            self.report_index(stack, index, length);
            return Ok(());
        };
        let Some(count) = usize::try_from(count).ok().filter(|&c| c >= 1) else {
            self.report(
                stack,
                ErrorKind::ArrayCountInvalid,
                &format!("Cannot remove {count} elements from an array"),
            );
            return Ok(());
        };
        array.borrow_mut().items.drain(at..(at + count).min(length));
        Ok(())
    }

    fn report_index(&mut self, stack: &Stack, index: i32, length: usize) {
        self.report(
            stack,
            ErrorKind::IndexOutOfRange,
            &format!("Array index {index} is out of range for {length} elements"),
        );
    }

    fn report_full(&mut self, stack: &Stack) {
        self.report(
            stack,
            ErrorKind::ArrayFull,
            &format!("Cannot grow an array beyond {MAX_SCRIPT_ARRAY_LENGTH} elements"),
        );
    }

    // Strings

    /// Both operands as text, joined; a result longer than [`MAX_STRING_BYTES`] logs an error and
    /// yields the empty string.
    fn concatenate(&mut self, stack: &Stack, a: &Value, b: &Value) -> Value {
        let (a, b) = (
            value::display(a, &self.world),
            value::display(b, &self.world),
        );
        if a.len() + b.len() > MAX_STRING_BYTES {
            self.report(
                stack,
                ErrorKind::StringTooLong,
                &format!("Cannot build a string longer than {MAX_STRING_BYTES} bytes"),
            );
            return Value::string("");
        }
        Value::Str((a + &b).into())
    }

    // Structs

    fn create_struct(&mut self, stack: &Stack, ty: &TypeRef) -> Value {
        let TypeRef::Struct(name) = ty else {
            self.report(
                stack,
                ErrorKind::NotAStruct,
                "struct_create writes to a variable that is not a struct",
            );
            return Value::None;
        };
        let Some(ty) = self.library.struct_type(name) else {
            self.report(
                stack,
                ErrorKind::NoSuchStructType,
                &format!("The struct type {name} does not exist"),
            );
            return Value::None;
        };
        Value::Struct(StructRef::new(ty))
    }

    fn struct_get(
        &mut self,
        stack: &Stack,
        structure: &Operand,
        member: &Name,
    ) -> Result<Option<Value>, Fatal> {
        let Some(structure) = self.structure(stack, structure, member)? else {
            return Ok(None);
        };
        let value = structure.member(member);
        if value.is_none() {
            self.report(
                stack,
                ErrorKind::NoSuchStructMember,
                &format!("The struct has no member {member}"),
            );
        }
        Ok(value)
    }

    fn struct_set(
        &mut self,
        stack: &Stack,
        structure: &Operand,
        member: &Name,
        value: &Operand,
    ) -> Result<(), Fatal> {
        let value = self.read(stack, value)?;
        let Some(structure) = self.structure(stack, structure, member)? else {
            return Ok(());
        };
        let index = structure.borrow().ty.member_index(member);
        match index {
            Some(index) => structure.borrow_mut().members[index] = value,
            None => self.report(
                stack,
                ErrorKind::NoSuchStructMember,
                &format!("The struct has no member {member}"),
            ),
        }
        Ok(())
    }

    fn structure(
        &mut self,
        stack: &Stack,
        operand: &Operand,
        member: &Name,
    ) -> Result<Option<StructRef>, Fatal> {
        let Value::Struct(structure) = self.read(stack, operand)? else {
            self.report(
                stack,
                ErrorKind::MemberOfNoneStruct,
                &format!("Cannot access member {member} of a None struct"),
            );
            return Ok(None);
        };
        Ok(Some(structure))
    }
}

fn no_function(name: &Name) -> String {
    format!("Unable to call {name} - the object has no such function")
}

fn no_global_function(script: &Name, name: &Name) -> String {
    format!("Unable to call {script}.{name} - the function does not exist")
}

fn wrong_argument_count(function: &FunctionDef, got: usize) -> String {
    format!(
        "Incorrect number of arguments passed to {}.{}. Expected {}, got {}",
        function.script,
        function.name,
        function.params.len(),
        got
    )
}

fn unresolved(name: &Name) -> Fatal {
    Fatal(format!("the identifier {name} names no variable"))
}

#[cfg(test)]
mod tests {
    use super::MAX_STRING_BYTES;
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::pex::{self, Value as Pex};
    use crate::papyrus::test_pex::{
        FunctionBuilder, boolean, float, func, id, int, none, script, string,
    };
    use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts, run_script, traces};
    use crate::papyrus::value::Value;

    /// Runs `body` as the `OnInit` of a script with a variable `result` of `result_type` and
    /// returns the variable afterwards.
    fn eval(result_type: &str, body: impl FnOnce(FunctionBuilder) -> FunctionBuilder) -> Value {
        let builder = script("T")
            .variable("result", result_type, none())
            .function(body(func("OnInit")));
        let (harness, _) = run_script(builder, "T");
        harness.variable(REF, "T", "result")
    }

    fn errors(harness: &Harness) -> u64 {
        harness.vm.stats().errors
    }

    #[test]
    fn integer_arithmetic_truncates_and_wraps() {
        let cases = [
            (Opcode::IAdd, 7, 5, 12),
            (Opcode::IAdd, i32::MAX, 1, i32::MIN),
            (Opcode::ISub, 7, 5, 2),
            (Opcode::ISub, i32::MIN, 1, i32::MAX),
            (Opcode::IMul, -7, 5, -35),
            (Opcode::IMul, 65_536, 65_536, 0),
            (Opcode::IDiv, 7, 2, 3),
            (Opcode::IDiv, -7, 2, -3),
            (Opcode::IDiv, i32::MIN, -1, i32::MIN),
            (Opcode::IMod, 7, 3, 1),
            (Opcode::IMod, -7, 3, -1),
            (Opcode::IMod, 7, -3, 1),
        ];
        for (opcode, a, b, expected) in cases {
            let result = eval("Int", |f| f.op(opcode, [id("result"), int(a), int(b)]));
            assert_eq!(result, Value::Int(expected), "{opcode} {a} {b}");
        }
    }

    #[test]
    fn float_arithmetic_follows_ieee() {
        let cases = [
            (Opcode::FAdd, 1.5, 2.25, 3.75),
            (Opcode::FSub, 1.5, 2.25, -0.75),
            (Opcode::FMul, 1.5, -2.0, -3.0),
            (Opcode::FDiv, 1.0, 4.0, 0.25),
        ];
        for (opcode, a, b, expected) in cases {
            let result = eval("Float", |f| {
                f.op(opcode, [id("result"), float(a), float(b)])
            });
            assert_eq!(result, Value::Float(expected), "{opcode} {a} {b}");
        }
    }

    #[test]
    fn division_and_modulo_by_zero_log_an_error_yield_zero_and_continue() {
        let cases = [
            (Opcode::IDiv, "Int", int(0), Value::Int(0)),
            (Opcode::IMod, "Int", int(0), Value::Int(0)),
            (Opcode::FDiv, "Float", float(0.0), Value::Float(0.0)),
        ];
        for (opcode, ty, zero, expected) in cases {
            let builder = script("T")
                .variable("result", ty, int(9))
                .variable("after", "Bool", none())
                .function(
                    func("OnInit")
                        .op(opcode, [id("result"), int(5), zero])
                        .op(Opcode::Assign, [id("after"), boolean(true)]),
                );
            let (harness, _) = run_script(builder, "T");
            assert_eq!(harness.variable(REF, "T", "result"), expected, "{opcode}");
            assert_eq!(harness.variable(REF, "T", "after"), Value::Bool(true));
            assert_eq!(errors(&harness), 1);
        }
    }

    #[test]
    fn mixed_operands_of_arithmetic_are_converted_to_the_opcode_type() {
        assert_eq!(
            eval("Int", |f| f
                .op(Opcode::IAdd, [id("result"), float(2.9), boolean(true)])),
            Value::Int(3)
        );
        assert_eq!(
            eval("Float", |f| f
                .op(Opcode::FAdd, [id("result"), int(2), float(0.5)])),
            Value::Float(2.5)
        );
    }

    #[test]
    fn unary_opcodes_negate() {
        let cases = [
            (Opcode::Not, "Bool", int(0), Value::Bool(true)),
            (Opcode::Not, "Bool", string("x"), Value::Bool(false)),
            (Opcode::Not, "Bool", none(), Value::Bool(true)),
            (Opcode::INeg, "Int", int(5), Value::Int(-5)),
            (Opcode::INeg, "Int", int(i32::MIN), Value::Int(i32::MIN)),
            (Opcode::FNeg, "Float", float(1.5), Value::Float(-1.5)),
        ];
        for (opcode, ty, operand, expected) in cases {
            let result = eval(ty, |f| f.op(opcode, [id("result"), operand.clone()]));
            assert_eq!(result, expected, "{opcode} {operand:?}");
        }
    }

    #[test]
    fn assign_copies_the_value() {
        assert_eq!(
            eval("String", |f| f
                .op(Opcode::Assign, [id("result"), string("x")])),
            Value::string("x")
        );
    }

    #[test]
    fn cast_converts_to_the_declared_type_of_the_destination() {
        let cases = [
            ("String", int(5), Value::string("5")),
            ("String", float(0.5), Value::string("0.500000")),
            ("Int", string("12abc"), Value::Int(12)),
            ("Float", int(3), Value::Float(3.0)),
            ("Bool", string(""), Value::Bool(false)),
            ("Var", int(3), Value::Int(3)),
        ];
        for (ty, operand, expected) in cases {
            let result = eval(ty, |f| f.op(Opcode::Cast, [id("result"), operand.clone()]));
            assert_eq!(result, expected, "{operand:?} as {ty}");
        }
    }

    #[test]
    fn comparisons_cover_numbers_strings_and_mixed_kinds() {
        let cases = [
            (Opcode::CmpEq, int(2), float(2.0), true),
            (Opcode::CmpEq, string("Abc"), string("aBC"), true),
            (Opcode::CmpEq, none(), none(), true),
            (Opcode::CmpEq, int(1), string("1"), false),
            (Opcode::CmpLt, int(1), int(2), true),
            (Opcode::CmpLt, int(2), int(2), false),
            (Opcode::CmpLte, int(2), int(2), true),
            (Opcode::CmpGt, float(2.5), int(2), true),
            (Opcode::CmpGte, int(2), float(2.5), false),
            (Opcode::CmpLt, string("apple"), string("Banana"), true),
            (Opcode::CmpGt, boolean(true), boolean(false), false),
        ];
        for (opcode, a, b, expected) in cases {
            let result = eval("Bool", |f| {
                f.op(opcode, [id("result"), a.clone(), b.clone()])
            });
            assert_eq!(result, Value::Bool(expected), "{opcode} {a:?} {b:?}");
        }
    }

    #[test]
    fn jumps_run_a_loop() {
        // i = 0; while i < 5: result += i; i += 1
        let result = eval("Int", |f| {
            f.local("i", "Int")
                .local("go", "Bool")
                .op(Opcode::CmpLt, [id("go"), id("i"), int(5)])
                .op(Opcode::JmpF, [id("go"), int(4)])
                .op(Opcode::IAdd, [id("result"), id("result"), id("i")])
                .op(Opcode::IAdd, [id("i"), id("i"), int(1)])
                .op(Opcode::Jmp, [int(-4)])
        });
        assert_eq!(result, Value::Int(10));
    }

    #[test]
    fn jmpt_jumps_on_truthy_values_only() {
        let cases = [(int(1), 0), (string("x"), 0), (int(0), 7), (none(), 7)];
        for (condition, expected) in cases {
            let result = eval("Int", |f| {
                f.op(Opcode::JmpT, [condition.clone(), int(2)])
                    .op(Opcode::Assign, [id("result"), int(7)])
            });
            assert_eq!(result, Value::Int(expected), "{condition:?}");
        }
    }

    #[test]
    fn strcat_converts_both_operands() {
        let result = eval("String", |f| {
            f.op(Opcode::StrCat, [id("result"), string("n="), int(4)])
                .op(Opcode::StrCat, [id("result"), id("result"), boolean(true)])
        });
        assert_eq!(result, Value::string("n=4True"));
    }

    /// Doubles `result`, starting from one byte, `times` times.
    fn doubled(times: usize) -> (Value, u64) {
        let builder = script("T")
            .variable("result", "String", none())
            .function((0..times).fold(
                func("OnInit").op(Opcode::Assign, [id("result"), string("x")]),
                |f, _| f.op(Opcode::StrCat, [id("result"), id("result"), id("result")]),
            ));
        let (harness, _) = run_script(builder, "T");
        (harness.variable(REF, "T", "result"), errors(&harness))
    }

    #[test]
    fn strcat_builds_a_string_of_exactly_the_limit() {
        let (result, errors) = doubled(20);

        let Value::Str(text) = result else {
            panic!("a string: {result:?}");
        };
        assert_eq!(text.len(), MAX_STRING_BYTES);
        assert_eq!(errors, 0);
    }

    #[test]
    fn strcat_past_the_limit_logs_an_error_and_yields_the_empty_string() {
        assert_eq!(doubled(21), (Value::string(""), 1));
    }

    #[test]
    fn a_method_call_passes_arguments_and_returns_its_value() {
        let builder = script("T")
            .variable("result", "Int", none())
            .function(
                func("Add")
                    .returns("Int")
                    .param("a", "Int")
                    .param("b", "Int")
                    .local("sum", "Int")
                    .op(Opcode::IAdd, [id("sum"), id("a"), id("b")])
                    .ret(id("sum")),
            )
            .function(func("OnInit").method("Add", id("self"), "result", vec![int(2), int(3)]));
        let (harness, _) = run_script(builder, "T");
        assert_eq!(harness.variable(REF, "T", "result"), Value::Int(5));
    }

    #[test]
    fn a_function_that_ends_without_return_yields_the_default_of_its_return_type() {
        let builder = script("T")
            .variable("result", "Int", int(9))
            .function(func("Nothing").returns("Int"))
            .function(func("OnInit").method("Nothing", id("self"), "result", vec![]));
        let (harness, _) = run_script(builder, "T");
        assert_eq!(harness.variable(REF, "T", "result"), Value::Int(0));
    }

    #[test]
    fn calling_a_method_on_none_logs_yields_the_default_and_continues() {
        let builder = script("T")
            .variable("result", "Int", int(9))
            .variable("after", "Bool", none())
            .function(
                func("OnInit")
                    .local("nothing", "ObjectReference")
                    .method("GetValue", id("nothing"), "result", vec![])
                    .op(Opcode::Assign, [id("after"), boolean(true)]),
            );
        let (harness, _) = run_script(builder, "T");
        assert_eq!(harness.variable(REF, "T", "result"), Value::Int(0));
        assert_eq!(harness.variable(REF, "T", "after"), Value::Bool(true));
        assert_eq!(errors(&harness), 1);
    }

    #[test]
    fn calling_a_missing_function_or_with_wrong_arguments_logs_and_continues() {
        let builder = script("T")
            .variable("a", "Int", int(9))
            .variable("b", "Int", int(9))
            .variable("c", "Int", int(9))
            .variable("d", "Int", int(9))
            .function(
                func("Two")
                    .returns("Int")
                    .param("x", "Int")
                    .param("y", "Int")
                    .ret(int(1)),
            )
            .function(
                func("OnInit")
                    .method("Missing", id("self"), "a", vec![])
                    .method("Two", id("self"), "b", vec![int(1), int(2), int(3)])
                    .method("Two", id("self"), "c", vec![int(1)])
                    .method("Two", id("self"), "d", vec![int(1), int(2)]),
            );
        let (harness, _) = run_script(builder, "T");
        for (name, expected) in [("a", 0), ("b", 0), ("c", 0), ("d", 1)] {
            assert_eq!(
                harness.variable(REF, "T", name),
                Value::Int(expected),
                "{name}"
            );
        }
        assert_eq!(errors(&harness), 3);
    }

    #[test]
    fn callparent_resolves_from_the_parent_of_the_declaring_script() {
        // Child -> Mid -> Base; Mid.Name calls Parent.Name, which must reach Base, not Mid again.
        let base = script("Base").function(func("Name").returns("String").ret(string("base")));
        let mid = script("Mid").parent("Base").function(
            func("Name")
                .returns("String")
                .local("up", "String")
                .call(Opcode::CallParent, [id("Name"), id("up")], [])
                .op(Opcode::StrCat, [id("up"), string("mid+"), id("up")])
                .ret(id("up")),
        );
        let child = script("Child")
            .parent("Mid")
            .variable("result", "String", none())
            .function(func("OnInit").call(Opcode::CallParent, [id("Name"), id("result")], []));
        let mut harness = Harness::new(Scripts::with_base_types().add(base).add(mid).add(child));
        harness.attach(REF, "Child");
        harness.run();
        assert_eq!(
            harness.variable(REF, "Child", "result"),
            Value::string("mid+base")
        );
    }

    #[test]
    fn callparent_without_a_parent_function_logs_and_continues() {
        let builder = script("T")
            .variable("result", "Int", int(4))
            .function(func("OnInit").call(Opcode::CallParent, [id("F"), id("result")], []));
        let (harness, _) = run_script(builder, "T");
        assert_eq!(harness.variable(REF, "T", "result"), Value::Int(0));
        assert_eq!(errors(&harness), 1);
    }

    #[test]
    fn callstatic_runs_a_global_script_function() {
        let math = script("Math").function(
            func("Twice")
                .global()
                .returns("Int")
                .param("x", "Int")
                .local("y", "Int")
                .op(Opcode::IMul, [id("y"), id("x"), int(2)])
                .ret(id("y")),
        );
        let user = script("T")
            .variable("result", "Int", none())
            .function(func("OnInit").global_call("Math", "Twice", "result", vec![int(21)]));
        let mut harness = Harness::new(Scripts::with_base_types().add(math).add(user));
        harness.attach(REF, "T");
        harness.run();
        assert_eq!(harness.variable(REF, "T", "result"), Value::Int(42));
    }

    #[test]
    fn callstatic_to_a_missing_script_logs_and_continues() {
        let builder = script("T")
            .variable("result", "Int", int(4))
            .function(func("OnInit").global_call("Nowhere", "F", "result", vec![]));
        let (harness, _) = run_script(builder, "T");
        assert_eq!(harness.variable(REF, "T", "result"), Value::Int(0));
        assert_eq!(errors(&harness), 1);
    }

    #[test]
    fn each_inheritance_level_keeps_its_own_variables() {
        let parent = script("Parent")
            .variable("count", "Int", int(1))
            .function(func("ParentCount").returns("Int").ret(id("count")));
        let child = script("Child")
            .parent("Parent")
            .variable("count", "Int", int(2))
            .variable("seen", "Int", none())
            .function(func("OnInit").method("ParentCount", id("self"), "seen", vec![]));
        let mut harness = Harness::new(Scripts::with_base_types().add(parent).add(child));
        harness.attach(REF, "Child");
        harness.run();
        assert_eq!(harness.variable(REF, "Child", "seen"), Value::Int(1));
        assert_eq!(harness.variable(REF, "Child", "count"), Value::Int(2));
    }

    #[test]
    fn auto_properties_read_and_write_their_variable_including_inherited_ones() {
        let parent = script("Parent")
            .variable("::Size_var", "Int", int(3))
            .auto_property("Size", "Int", "::Size_var");
        let child = script("Child")
            .parent("Parent")
            .variable("before", "Int", none())
            .variable("after", "Int", none())
            .function(
                func("OnInit")
                    .op(Opcode::PropGet, [id("Size"), id("self"), id("before")])
                    .op(Opcode::PropSet, [id("Size"), id("self"), int(8)])
                    .op(Opcode::PropGet, [id("size"), id("self"), id("after")]),
            );
        let mut harness = Harness::new(Scripts::with_base_types().add(parent).add(child));
        harness.attach(REF, "Child");
        harness.run();
        assert_eq!(harness.variable(REF, "Child", "before"), Value::Int(3));
        assert_eq!(harness.variable(REF, "Child", "after"), Value::Int(8));
    }

    #[test]
    fn full_properties_run_their_getter_and_setter() {
        let builder = script("T")
            .variable("stored", "Int", int(5))
            .variable("result", "Int", none())
            .accessor_property(
                "Doubled",
                "Int",
                Some(
                    func("")
                        .returns("Int")
                        .local("t", "Int")
                        .op(Opcode::IMul, [id("t"), id("stored"), int(2)])
                        .ret(id("t")),
                ),
                Some(
                    func("")
                        .param("value", "Int")
                        .op(Opcode::IDiv, [id("stored"), id("value"), int(2)]),
                ),
            )
            .function(
                func("OnInit")
                    .op(Opcode::PropSet, [id("Doubled"), id("self"), int(30)])
                    .op(Opcode::PropGet, [id("Doubled"), id("self"), id("result")]),
            );
        let (harness, _) = run_script(builder, "T");
        assert_eq!(harness.variable(REF, "T", "stored"), Value::Int(15));
        assert_eq!(harness.variable(REF, "T", "result"), Value::Int(30));
    }

    /// `B` holds its own lock mid-handler (preempted by the budget) when `A` reads `B.Label`.
    #[test]
    fn reading_an_auto_property_of_another_object_waits_for_its_lock() {
        let b = script("B")
            .parent("ObjectReference")
            .variable("::Label_var", "String", string("early"))
            .auto_property("Label", "String", "::Label_var")
            .function(
                func("OnActivate")
                    .op(Opcode::Nop, [])
                    .op(Opcode::Nop, [])
                    .op(Opcode::Assign, [id("::Label_var"), string("late")]),
            );
        let a = script("A")
            .parent("ObjectReference")
            .variable("::Target_var", "B", none())
            .auto_property("Target", "B", "::Target_var")
            .function(
                func("OnActivate")
                    .local("label", "String")
                    .op(
                        Opcode::PropGet,
                        [id("Label"), id("::Target_var"), id("label")],
                    )
                    .trace(id("label")),
            );
        let mut harness = Harness::new(Scripts::with_base_types().add(b).add(a));
        harness.attach("b", "B");
        let target = crate::papyrus::properties::parse_properties(
            r#"[{"name": "Target", "type": "object", "value": {"form_key": "b", "alias": -1}}]"#,
        )
        .unwrap();
        harness.attach_with("a", "A", &target);
        harness.run();
        harness.post("OnActivate", "b", &[]);
        harness.post("OnActivate", "a", &[]);
        harness.run_for(0.0, 2);

        assert_eq!(traces(&harness.run()), ["late"]);
    }

    /// A native getter without an implementation follows the unbound-native policy.
    #[test]
    fn a_native_property_getter_without_an_implementation_yields_the_default_and_is_counted() {
        let reference = script("ObjectReference").parent("Form").accessor_property(
            "Height",
            "Float",
            Some(func("Height").native().returns("Float")),
            None,
        );
        let user = script("T")
            .parent("ObjectReference")
            .variable("result", "Float", float(9.0))
            .function(func("OnInit").op(Opcode::PropGet, [id("Height"), id("self"), id("result")]));
        let mut harness = Harness::new(Scripts::with_base_types().add(reference).add(user));
        harness.attach(REF, "T");
        harness.run();
        assert_eq!(harness.variable(REF, "T", "result"), Value::Float(0.0));
        let stats = harness.vm.stats();
        assert_eq!(
            stats.unbound_natives.get("ObjectReference.Height"),
            Some(&1)
        );
        assert_eq!(stats.errors, 0);
    }

    /// `Quest.GetStageDone` is implemented in script over a native; a form of that type without
    /// an attached script still answers it.
    #[test]
    fn a_scripted_function_of_a_native_type_runs_on_a_form_without_scripts() {
        let quest = script("Quest")
            .parent("Form")
            .function(
                func("IsStageDoneUnbound")
                    .native()
                    .returns("Bool")
                    .param("aiStage", "Int"),
            )
            .function(
                func("GetStageDone")
                    .returns("Bool")
                    .param("aiStage", "Int")
                    .local("done", "Bool")
                    .method(
                        "IsStageDoneUnbound",
                        id("self"),
                        "done",
                        vec![id("aiStage")],
                    )
                    .op(Opcode::Not, [id("done"), id("done")])
                    .ret(id("done")),
            );
        let user = script("T")
            .parent("ObjectReference")
            .variable("result", "Bool", none())
            .function(func("OnActivate").param("akQuest", "Quest").method(
                "GetStageDone",
                id("akQuest"),
                "result",
                vec![int(10)],
            ));
        let mut harness = Harness::new(Scripts::with_base_types().add(quest).add(user));
        harness.attach(REF, "T");
        let quest = harness
            .vm
            .form_value(&crate::papyrus::test_vm::host_form("q", "Quest"));
        harness.post("OnActivate", REF, &[quest]);
        harness.run();

        assert_eq!(harness.variable(REF, "T", "result"), Value::Bool(true));
        let stats = harness.vm.stats();
        assert_eq!(
            stats.unbound_natives.get("Quest.IsStageDoneUnbound"),
            Some(&1)
        );
        assert_eq!(stats.errors, 0);
    }

    #[test]
    fn properties_of_another_object_are_reached_through_its_script() {
        let other = script("Other")
            .parent("ObjectReference")
            .variable("::Label_var", "String", string("other"))
            .auto_property("Label", "String", "::Label_var");
        let user = script("T")
            .parent("ObjectReference")
            .variable("::Target_var", "Other", none())
            .variable("result", "String", none())
            .auto_property("Target", "Other", "::Target_var")
            .function(func("OnActivate").op(
                Opcode::PropGet,
                [id("Label"), id("::Target_var"), id("result")],
            ));
        let mut harness = Harness::new(Scripts::with_base_types().add(other).add(user));
        harness.attach("other", "Other");
        let properties = crate::papyrus::properties::parse_properties(
            r#"[{"name": "Target", "type": "object", "value": {"form_key": "other", "alias": -1}}]"#,
        )
        .unwrap();
        harness.attach_with(REF, "T", &properties);
        harness.post("OnActivate", REF, &[]);
        harness.run();
        assert_eq!(harness.variable(REF, "T", "result"), Value::string("other"));
    }

    #[test]
    fn property_errors_log_and_continue() {
        let read_only = pex::Property {
            name: "Fixed".into(),
            type_name: "Int".into(),
            doc: String::new(),
            user_flags: 0,
            flags: pex::PROPERTY_READ | pex::PROPERTY_AUTO,
            kind: pex::PropertyKind::Auto {
                variable: "::Fixed_var".into(),
            },
        };
        let builder = script("T")
            .variable("::Fixed_var", "Int", int(1))
            .property(read_only)
            .accessor_property("WriteOnly", "Int", None, Some(func("").param("v", "Int")))
            .variable("a", "Int", int(9))
            .variable("b", "Int", int(9))
            .variable("c", "Int", int(9))
            .function(
                func("OnInit")
                    .local("nothing", "T")
                    .op(Opcode::PropSet, [id("Fixed"), id("self"), int(2)])
                    .op(Opcode::PropGet, [id("WriteOnly"), id("self"), id("a")])
                    .op(Opcode::PropGet, [id("Missing"), id("self"), id("b")])
                    .op(Opcode::PropGet, [id("Fixed"), id("nothing"), id("c")]),
            );
        let (harness, _) = run_script(builder, "T");
        assert_eq!(harness.variable(REF, "T", "::Fixed_var"), Value::Int(1));
        for name in ["a", "b", "c"] {
            assert_eq!(harness.variable(REF, "T", name), Value::Int(0), "{name}");
        }
        assert_eq!(errors(&harness), 4);
    }

    /// Runs `body` with a local `arr` of `Int[]` and a local `text` of `String`; returns the
    /// `Var` variable `result` and the error count.
    fn array_eval(body: impl FnOnce(FunctionBuilder) -> FunctionBuilder) -> (Value, u64) {
        let on_init = body(func("OnInit").local("arr", "Int[]").local("text", "String"));
        let builder = script("T")
            .variable("result", "Var", none())
            .function(on_init);
        let (harness, _) = run_script(builder, "T");
        (harness.variable(REF, "T", "result"), errors(&harness))
    }

    /// An edit of a function under construction.
    type Change = fn(FunctionBuilder) -> FunctionBuilder;

    /// `arr = new Int[n]` followed by `arr[i] = values[i]`.
    fn filled(f: FunctionBuilder, values: &[i32]) -> FunctionBuilder {
        let mut f = f.op(Opcode::ArrayCreate, [id("arr"), int(values.len() as i32)]);
        for (index, value) in values.iter().enumerate() {
            f = f.op(
                Opcode::ArraySetElement,
                [id("arr"), int(index as i32), int(*value)],
            );
        }
        f
    }

    /// `result = arr as String`.
    fn show_array(f: FunctionBuilder) -> FunctionBuilder {
        f.op(Opcode::Cast, [id("text"), id("arr")])
            .op(Opcode::Assign, [id("result"), id("text")])
    }

    #[test]
    fn array_create_fills_defaults_and_length_counts_them() {
        let length = array_eval(|f| {
            f.op(Opcode::ArrayCreate, [id("arr"), int(3)])
                .op(Opcode::ArrayLength, [id("result"), id("arr")])
        });
        assert_eq!(length, (Value::Int(3), 0));
        let element = array_eval(|f| {
            f.op(Opcode::ArrayCreate, [id("arr"), int(3)])
                .op(Opcode::ArrayGetElement, [id("result"), id("arr"), int(2)])
        });
        assert_eq!(element, (Value::Int(0), 0));
    }

    #[test]
    fn array_create_accepts_zero_to_128_elements() {
        let cases = [
            (0, Value::Int(0), 0),
            (128, Value::Int(128), 0),
            (129, Value::Int(0), 2),
            (-1, Value::Int(0), 2),
        ];
        for (length, expected, error_count) in cases {
            let result = array_eval(|f| {
                f.op(Opcode::ArrayCreate, [id("arr"), int(length)])
                    .op(Opcode::ArrayLength, [id("result"), id("arr")])
            });
            assert_eq!(result, (expected, error_count), "length {length}");
        }
    }

    #[test]
    fn array_elements_are_set_and_read() {
        let result = array_eval(|f| {
            filled(f, &[4, 5, 6]).op(Opcode::ArrayGetElement, [id("result"), id("arr"), int(1)])
        });
        assert_eq!(result, (Value::Int(5), 0));
    }

    #[test]
    fn out_of_range_indices_log_and_yield_the_default_or_change_nothing() {
        for index in [-1, 2] {
            let result = array_eval(|f| {
                filled(f, &[4, 5])
                    .op(Opcode::ArraySetElement, [id("arr"), int(index), int(9)])
                    .op(
                        Opcode::ArrayGetElement,
                        [id("result"), id("arr"), int(index)],
                    )
            });
            assert_eq!(result, (Value::None, 2), "index {index}");
        }
    }

    #[test]
    fn none_arrays_log_and_yield_defaults() {
        let result = array_eval(|f| {
            f.op(Opcode::ArrayLength, [id("result"), id("arr")])
                .op(Opcode::ArrayAdd, [id("arr"), int(1), int(1)])
        });
        assert_eq!(result, (Value::Int(0), 2));
    }

    #[test]
    fn find_and_rfind_search_from_the_start_index() {
        let cases = [
            (Opcode::ArrayFindElement, 5, 0, 1),
            (Opcode::ArrayFindElement, 5, 2, 3),
            (Opcode::ArrayFindElement, 5, -4, 1),
            (Opcode::ArrayFindElement, 5, 9, -1),
            (Opcode::ArrayFindElement, 8, 0, -1),
            (Opcode::ArrayRFindElement, 5, -1, 3),
            (Opcode::ArrayRFindElement, 5, 2, 1),
            (Opcode::ArrayRFindElement, 5, 0, -1),
            (Opcode::ArrayRFindElement, 5, 99, 3),
        ];
        for (opcode, element, start, expected) in cases {
            let (result, _) = array_eval(|f| {
                filled(f, &[4, 5, 6, 5])
                    .op(opcode, [id("arr"), id("result"), int(element), int(start)])
            });
            assert_eq!(
                result,
                Value::Int(expected),
                "{opcode} {element} from {start}"
            );
        }
    }

    #[test]
    fn find_compares_strings_ignoring_case() {
        let on_init = func("OnInit")
            .local("arr", "String[]")
            .op(Opcode::ArrayCreate, [id("arr"), int(2)])
            .op(
                Opcode::ArraySetElement,
                [id("arr"), int(1), string("Hello")],
            )
            .op(
                Opcode::ArrayFindElement,
                [id("arr"), id("result"), string("hELLO"), int(0)],
            );
        let builder = script("T")
            .variable("result", "Int", none())
            .function(on_init);
        let (harness, _) = run_script(builder, "T");
        assert_eq!(harness.variable(REF, "T", "result"), Value::Int(1));
    }

    #[test]
    fn add_insert_remove_and_clear_change_the_elements() {
        let cases: [(Change, &str); 7] = [
            (
                |f| f.op(Opcode::ArrayAdd, [id("arr"), int(9), int(2)]),
                "[1, 2, 9, 9]",
            ),
            (
                |f| f.op(Opcode::ArrayInsert, [id("arr"), int(9), int(1)]),
                "[1, 9, 2]",
            ),
            (
                |f| f.op(Opcode::ArrayInsert, [id("arr"), int(9), int(2)]),
                "[1, 2, 9]",
            ),
            (
                |f| f.op(Opcode::ArrayRemove, [id("arr"), int(0), int(1)]),
                "[2]",
            ),
            (
                |f| f.op(Opcode::ArrayRemove, [id("arr"), int(1), int(5)]),
                "[1]",
            ),
            (
                |f| {
                    f.op(Opcode::ArrayAdd, [id("arr"), int(3), int(1)])
                        .op(Opcode::ArrayRemove, [id("arr"), int(0), int(2)])
                },
                "[3]",
            ),
            (|f| f.op(Opcode::ArrayClear, [id("arr")]), "[]"),
        ];
        for (change, expected) in cases {
            let result = array_eval(|f| show_array(change(filled(f, &[1, 2]))));
            assert_eq!(result, (Value::string(expected), 0), "{expected}");
        }
    }

    #[test]
    fn remove_last_drops_the_last_element_and_ignores_an_empty_array() {
        for (values, expected) in [(&[1, 2][..], "[1]"), (&[][..], "[]")] {
            let result = array_eval(|f| {
                show_array(filled(f, values).op(Opcode::ArrayRemoveLast, [id("arr")]))
            });
            assert_eq!(result, (Value::string(expected), 0));
        }
    }

    #[test]
    fn invalid_array_changes_log_and_change_nothing() {
        let cases: [(&str, Change); 5] = [
            ("add zero", |f| {
                f.op(Opcode::ArrayAdd, [id("arr"), int(9), int(0)])
            }),
            ("insert past end", |f| {
                f.op(Opcode::ArrayInsert, [id("arr"), int(9), int(3)])
            }),
            ("remove out of range", |f| {
                f.op(Opcode::ArrayRemove, [id("arr"), int(2), int(1)])
            }),
            ("remove zero", |f| {
                f.op(Opcode::ArrayRemove, [id("arr"), int(0), int(0)])
            }),
            ("grow past 128", |f| {
                f.op(Opcode::ArrayAdd, [id("arr"), int(9), int(127)])
            }),
        ];
        for (label, change) in cases {
            let result = array_eval(|f| show_array(change(filled(f, &[1, 2]))));
            assert_eq!(result, (Value::string("[1, 2]"), 1), "{label}");
        }
    }

    #[test]
    fn array_errors_are_counted_by_what_went_wrong() {
        let on_init = func("OnInit")
            .local("arr", "Int[]")
            .op(Opcode::ArrayCreate, [id("arr"), int(129)])
            .op(Opcode::ArrayCreate, [id("arr"), int(128)])
            .op(Opcode::ArrayAdd, [id("arr"), int(9), int(0)])
            .op(Opcode::ArrayRemove, [id("arr"), int(0), int(-1)])
            .op(Opcode::ArrayAdd, [id("arr"), int(9), int(1)]);
        let (harness, _) = run_script(script("T").function(on_init), "T");

        assert_eq!(
            harness.vm.stats().errors_by_kind,
            [
                ("Cannot create an array of N elements, the limit is N", 1),
                ("Cannot add or remove N elements of an array", 2),
                ("Cannot grow an array beyond N elements", 1),
            ]
        );
    }

    #[test]
    fn insert_into_a_full_array_logs_and_changes_nothing() {
        let (length, errors) = array_eval(|f| {
            f.op(Opcode::ArrayCreate, [id("arr"), int(128)])
                .op(Opcode::ArrayInsert, [id("arr"), int(9), int(0)])
                .op(Opcode::ArrayLength, [id("result"), id("arr")])
        });
        assert_eq!((length, errors), (Value::Int(128), 1));
    }

    #[test]
    fn arrays_are_shared_by_reference() {
        let (result, _) = array_eval(|f| {
            filled(f, &[1])
                .local("alias", "Int[]")
                .op(Opcode::Assign, [id("alias"), id("arr")])
                .op(Opcode::ArraySetElement, [id("alias"), int(0), int(7)])
                .op(Opcode::ArrayGetElement, [id("result"), id("arr"), int(0)])
        });
        assert_eq!(result, Value::Int(7));
    }

    /// Runs `body` with a local `p` of the struct `T#Point { Int x = 1, String label = "a" }`.
    fn struct_eval(body: impl FnOnce(FunctionBuilder) -> FunctionBuilder) -> (Value, u64) {
        let builder = script("T")
            .struct_def(
                "Point",
                &[("x", "Int", int(1)), ("label", "String", string("a"))],
            )
            .variable("result", "Var", none())
            .function(body(func("OnInit").local("p", "T#Point")));
        let (harness, _) = run_script(builder, "T");
        (harness.variable(REF, "T", "result"), errors(&harness))
    }

    #[test]
    fn struct_create_uses_member_defaults() {
        let result = struct_eval(|f| {
            f.op(Opcode::StructCreate, [id("p")])
                .op(Opcode::StructGet, [id("result"), id("p"), id("label")])
        });
        assert_eq!(result, (Value::string("a"), 0));
    }

    #[test]
    fn struct_members_are_set_and_shared_by_reference() {
        let (result, _) = struct_eval(|f| {
            f.local("q", "T#Point")
                .op(Opcode::StructCreate, [id("p")])
                .op(Opcode::Assign, [id("q"), id("p")])
                .op(Opcode::StructSet, [id("q"), id("X"), int(5)])
                .op(Opcode::StructGet, [id("result"), id("p"), id("x")])
        });
        assert_eq!(result, Value::Int(5));
    }

    #[test]
    fn struct_errors_log_and_continue() {
        let result = struct_eval(|f| {
            f.op(Opcode::StructGet, [id("result"), id("p"), id("x")])
                .op(Opcode::StructSet, [id("p"), id("x"), int(1)])
                .op(Opcode::StructCreate, [id("p")])
                .op(Opcode::StructGet, [id("result"), id("p"), id("missing")])
        });
        assert_eq!(result, (Value::None, 3));
    }

    #[test]
    fn findstruct_searches_a_member() {
        let cases = [
            (Opcode::ArrayFindStruct, 0, 1),
            (Opcode::ArrayFindStruct, 2, -1),
            (Opcode::ArrayRFindStruct, -1, 1),
        ];
        for (opcode, start, expected) in cases {
            let (result, _) = struct_eval(|f| {
                f.local("arr", "T#Point[]")
                    .op(Opcode::ArrayCreate, [id("arr"), int(3)])
                    .op(Opcode::StructCreate, [id("p")])
                    .op(Opcode::ArraySetElement, [id("arr"), int(0), id("p")])
                    .op(Opcode::StructCreate, [id("p")])
                    .op(Opcode::StructSet, [id("p"), id("x"), int(7)])
                    .op(Opcode::ArraySetElement, [id("arr"), int(1), id("p")])
                    .op(
                        opcode,
                        [id("arr"), id("result"), id("x"), int(7), int(start)],
                    )
            });
            assert_eq!(result, Value::Int(expected), "{opcode} from {start}");
        }
    }

    #[test]
    fn is_checks_the_runtime_type() {
        let cases = [
            (int(1), "Int", true),
            (int(1), "Float", false),
            (none(), "Var", false),
            (id("self"), "T", true),
            (id("self"), "ObjectReference", true),
            (id("self"), "Actor", false),
        ];
        for (operand, ty, expected) in cases {
            let builder = script("T")
                .parent("ObjectReference")
                .variable("result", "Bool", none())
                .function(func("OnInit").op(Opcode::Is, [id("result"), operand.clone(), id(ty)]));
            let (harness, _) = run_script(builder, "T");
            assert_eq!(
                harness.variable(REF, "T", "result"),
                Value::Bool(expected),
                "{operand:?} is {ty}"
            );
        }
    }

    #[test]
    fn a_var_holds_any_value_and_casts_from_what_it_holds() {
        let result = eval("Int", |f| {
            f.local("v", "Var")
                .op(Opcode::Assign, [id("v"), string("41")])
                .op(Opcode::Cast, [id("result"), id("v")])
                .op(Opcode::IAdd, [id("result"), id("result"), int(1)])
        });
        assert_eq!(result, Value::Int(42));
    }

    #[test]
    fn an_unresolved_identifier_ends_only_its_own_stack() {
        let broken = script("Broken").variable("after", "Bool", none()).function(
            func("OnInit")
                .op(Opcode::Assign, [id("after"), id("ghost")])
                .op(Opcode::Assign, [id("after"), boolean(true)]),
        );
        let healthy = script("Healthy")
            .variable("after", "Bool", none())
            .function(func("OnInit").op(Opcode::Assign, [id("after"), boolean(true)]));
        let mut harness = Harness::new(Scripts::with_base_types().add(broken).add(healthy));
        harness.attach("a", "Broken");
        harness.attach("b", "Healthy");
        harness.run();
        assert_eq!(harness.variable("a", "Broken", "after"), Value::Bool(false));
        assert_eq!(harness.variable("b", "Healthy", "after"), Value::Bool(true));
        assert_eq!(harness.vm.stats().stacks_alive, 0);
        assert_eq!(errors(&harness), 1);
    }

    fn arbitrary_operand() -> impl proptest::strategy::Strategy<Value = Pex> {
        use proptest::prelude::*;
        prop_oneof![
            prop::sample::select(vec!["i", "f", "s", "b", "v", "arr", "p", "member", "self"])
                .prop_map(id),
            Just(none()),
            any::<i32>().prop_map(int),
            (-3.0_f32..3.0).prop_map(float),
            any::<bool>().prop_map(boolean),
            "[a-z]{0,3}".prop_map(|text| string(&text)),
        ]
    }

    fn arbitrary_destination() -> impl proptest::strategy::Strategy<Value = Pex> {
        use proptest::prelude::*;
        prop::sample::select(vec![
            "i",
            "f",
            "s",
            "b",
            "v",
            "arr",
            "p",
            "member",
            "::nonevar",
        ])
        .prop_map(id)
    }

    fn arbitrary_name() -> impl proptest::strategy::Strategy<Value = Pex> {
        use proptest::prelude::*;
        prop::sample::select(vec![
            "Helper",
            "OnInit",
            "x",
            "Prop",
            "Missing",
            "T",
            "Debug",
            "Trace",
            "Int",
            "T#Point",
            "GotoState",
            "Wait",
        ])
        .prop_map(id)
    }

    /// One instruction with operands of the right shape: a destination where the opcode writes,
    /// a name where it expects one, and the absolute jump target to patch in later.
    fn arbitrary_instruction()
    -> impl proptest::strategy::Strategy<Value = (Opcode, Vec<Pex>, Vec<Pex>, usize)> {
        use proptest::prelude::*;
        (
            0..47_u8,
            prop::collection::vec(arbitrary_operand(), 3),
            arbitrary_destination(),
            prop::collection::vec(arbitrary_name(), 2),
            prop::collection::vec(arbitrary_operand(), 0..3),
            0..16_usize,
        )
            .prop_map(|(byte, values, dest, names, args, target)| {
                let opcode = Opcode::from_byte(byte).expect("bytes below 47 are opcodes");
                let operands = shaped_operands(opcode, &values, &dest, &names);
                let varargs = if opcode.has_varargs() {
                    args
                } else {
                    Vec::new()
                };
                (opcode, operands, varargs, target)
            })
    }

    fn shaped_operands(opcode: Opcode, values: &[Pex], dest: &Pex, names: &[Pex]) -> Vec<Pex> {
        use Opcode as O;
        let v = |i: usize| values[i].clone();
        let d = || dest.clone();
        let n = |i: usize| names[i].clone();
        match opcode {
            O::Nop => vec![],
            O::Jmp => vec![int(0)],
            O::JmpT | O::JmpF => vec![v(0), int(0)],
            O::CallMethod | O::PropGet => vec![n(0), v(0), d()],
            O::CallParent => vec![n(0), d()],
            O::CallStatic => vec![n(0), n(1), d()],
            O::Return | O::ArrayRemoveLast | O::ArrayClear => vec![v(0)],
            O::PropSet => vec![n(0), v(0), v(1)],
            O::StructCreate => vec![d()],
            O::StructGet | O::Is => vec![d(), v(0), n(0)],
            O::StructSet => vec![v(0), n(0), v(1)],
            O::ArraySetElement | O::ArrayAdd | O::ArrayInsert | O::ArrayRemove => {
                vec![v(0), v(1), v(2)]
            }
            O::ArrayFindElement | O::ArrayRFindElement => vec![v(0), d(), v(1), v(2)],
            O::ArrayFindStruct | O::ArrayRFindStruct => vec![v(0), d(), n(0), v(1), v(2)],
            _ => std::iter::once(d())
                .chain((1..opcode.operand_count()).map(|i| v(i - 1)))
                .collect(),
        }
    }

    /// Replaces the zero jump offset so the jump lands on `target`, which may be one past the end.
    fn jump_to(opcode: Opcode, mut operands: Vec<Pex>, from: usize, target: usize) -> Vec<Pex> {
        let offset = int(target as i32 - from as i32);
        match opcode {
            Opcode::Jmp => operands[0] = offset,
            Opcode::JmpT | Opcode::JmpF => operands[1] = offset,
            _ => {}
        }
        operands
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        #[test]
        fn random_instruction_sequences_never_panic(
            instructions in proptest::collection::vec(arbitrary_instruction(), 1..16),
        ) {
            let length = instructions.len();
            let mut body = func("OnInit")
                .local("i", "Int")
                .local("f", "Float")
                .local("s", "String")
                .local("b", "Bool")
                .local("v", "Var")
                .local("arr", "Int[]")
                .local("p", "T#Point");
            for (index, (opcode, operands, varargs, target)) in instructions.into_iter().enumerate() {
                let operands = jump_to(opcode, operands, index, target.min(length));
                body = body.call(opcode, operands, varargs);
            }
            let builder = script("T")
                .parent("ObjectReference")
                .struct_def("Point", &[("x", "Int", int(0))])
                .variable("member", "Int", none())
                .variable("::Prop_var", "Int", none())
                .auto_property("Prop", "Int", "::Prop_var")
                .function(func("Helper").returns("Int").param("a", "Int").ret(id("a")))
                .function(body);
            let mut harness = Harness::new(Scripts::with_base_types().add(builder));
            harness.attach(REF, "T");
            harness.run_for(0.0, 500);
            harness.post("OnInit", REF, &[]);
            harness.run_for(1.0, 500);
        }
    }
}
