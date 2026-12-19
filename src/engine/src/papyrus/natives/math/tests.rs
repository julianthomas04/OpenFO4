use crate::papyrus::test_pex::{ObjectBuilder, float, func, none, script};
use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts};
use crate::papyrus::value::Value;

/// `Math` as a script declares its natives, written for these tests.
fn math_script() -> ObjectBuilder {
    let one = |name: &str, returns: &str| {
        func(name)
            .native()
            .global()
            .returns(returns)
            .param("afValue", "Float")
    };
    script("Math")
        .function(one("abs", "Float"))
        .function(one("acos", "Float"))
        .function(one("asin", "Float"))
        .function(one("atan", "Float"))
        .function(one("cos", "Float"))
        .function(one("sin", "Float"))
        .function(one("tan", "Float"))
        .function(one("sqrt", "Float"))
        .function(one("DegreesToRadians", "Float"))
        .function(one("RadiansToDegrees", "Float"))
        .function(one("Floor", "Int"))
        .function(one("Ceiling", "Int"))
        .function(
            func("pow")
                .native()
                .global()
                .returns("Float")
                .param("x", "Float")
                .param("y", "Float"),
        )
}

/// What `Math.<function>(args)` returns, called by a script's `OnInit`.
fn call(function: &str, returns: &str, args: &[f32]) -> Value {
    let caller = script("Caller")
        .parent("ObjectReference")
        .variable("result", returns, none())
        .function(func("OnInit").global_call(
            "Math",
            function,
            "result",
            args.iter().map(|arg| float(*arg)).collect(),
        ));
    let mut harness = Harness::new(Scripts::with_base_types().add(math_script()).add(caller));
    harness.attach(REF, "Caller");
    harness.run();
    harness.variable(REF, "Caller", "result")
}

fn float_of(value: &Value) -> f32 {
    match value {
        Value::Float(float) => *float,
        other => panic!("not a Float: {other:?}"),
    }
}

fn assert_close(function: &str, args: &[f32], expected: f32) {
    let got = float_of(&call(function, "Float", args));
    assert!(
        (got - expected).abs() < 1e-4,
        "{function}{args:?} = {got}, expected {expected}"
    );
}

#[test]
fn abs_sqrt_and_pow_compute_their_values() {
    assert_close("abs", &[-2.5], 2.5);
    assert_close("sqrt", &[16.0], 4.0);
    assert_close("pow", &[2.0, 10.0], 1024.0);
    assert_close("pow", &[9.0, 0.5], 3.0);
}

#[test]
fn trigonometry_takes_and_gives_degrees() {
    assert_close("sin", &[90.0], 1.0);
    assert_close("cos", &[180.0], -1.0);
    assert_close("tan", &[45.0], 1.0);
    assert_close("asin", &[1.0], 90.0);
    assert_close("acos", &[0.0], 90.0);
    assert_close("atan", &[1.0], 45.0);
}

#[test]
fn degrees_and_radians_convert_both_ways() {
    assert_close("DegreesToRadians", &[180.0], std::f32::consts::PI);
    assert_close("RadiansToDegrees", &[std::f32::consts::FRAC_PI_2], 90.0);
}

#[test]
fn floor_and_ceiling_round_down_and_up_to_an_int_also_below_zero() {
    assert_eq!(call("Floor", "Int", &[2.7]), Value::Int(2));
    assert_eq!(call("Floor", "Int", &[-2.2]), Value::Int(-3));
    assert_eq!(call("Ceiling", "Int", &[2.2]), Value::Int(3));
    assert_eq!(call("Ceiling", "Int", &[-2.7]), Value::Int(-2));
    assert_eq!(call("Floor", "Int", &[3.0]), Value::Int(3));
}

/// The undocumented edges, as chosen (see the module documentation).
#[test]
fn values_outside_a_domain_give_nan_and_rounding_saturates_at_the_int_range() {
    assert!(float_of(&call("sqrt", "Float", &[-1.0])).is_nan());
    assert!(float_of(&call("asin", "Float", &[2.0])).is_nan());
    assert_eq!(call("Floor", "Int", &[1e20]), Value::Int(i32::MAX));
    assert_eq!(call("Ceiling", "Int", &[-1e20]), Value::Int(i32::MIN));
    assert_eq!(call("Floor", "Int", &[f32::NAN]), Value::Int(0));
}
