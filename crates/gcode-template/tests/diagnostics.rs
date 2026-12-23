use gcode_template::{Context, Dialect, ErrorCode, EvalOptions, Template};
use proptest::prelude::*;

fn compile(s: &str) -> gcode_template::Result<Template> {
    Template::compile(s, Dialect::BambuStudio)
}

#[test]
fn malformed_syntax_is_rejected_with_a_source_location() {
    use ErrorCode::*;
    for (s, code) in [
        ("{if true}abc", UnclosedBlock),
        ("{else}", Syntax),
        ("{elsif true}", Syntax),
        ("{endif}", Syntax),
        ("{if true}{else}{else}{endif}", Syntax),
        ("{if true}{else}{elsif true}{endif}", Syntax),
        ("{}", Syntax),
        ("[foo", Syntax),
        ("{a[2}", Syntax),
        ("{a[2] + }", Syntax),
        (r#"{"text}"#, Syntax),
        ("{7.2e+}", Syntax),
        ("{1e999}", NumericRange),
        ("{2147483648}", NumericRange),
        ("{-2147483648}", NumericRange),
        ("{max()}", Arity),
        ("{digits(1)}", Arity),
        ("{round(1,2,3,4)}", Arity),
        ("{local t = 1}", Unsupported),
        ("{mystery(1)}", Unsupported),
        ("{a =~ /[x/}", InvalidPattern),
        ("{a =~ /x}", Syntax),
        ("{a =~ x}", Syntax),
        ("{a ? b}", Syntax),
        ("{a = 1}", Syntax),
    ] {
        let err = compile(s).unwrap_err();
        assert_eq!(err.code, code, "{s} → {err}");
        assert!(s.get(err.span.range()).is_some(), "{s} → {err}");
        assert!(!err.message.is_empty());
    }
}

#[test]
fn diagnostics_use_utf8_byte_ranges_and_one_based_character_columns() {
    let source = "M105\r\n; 🔥 {nozzle_temp}";
    let t = compile(source).unwrap();
    let err = t.evaluate(&Context::default()).unwrap_err();
    assert_eq!(err.code, ErrorCode::MissingVariable);
    assert_eq!(err.span.line_column(source), Some((2, 6)));
    assert_eq!(&source[err.span.range()], "nozzle_temp");
    assert_eq!(err.span.line_column(""), None);
    let source = "λ {✓}";
    let err = compile(source).unwrap_err();
    assert_eq!(&source[err.span.range()], "✓");
}

#[test]
fn invalid_operations_do_not_produce_an_expansion() {
    use ErrorCode::*;
    let mut ctx = Context::default();
    ctx.set_array("t", [1, 2]).unwrap();
    ctx.set("inf", f64::INFINITY);
    ctx.state.seed = Some(0);
    for (s, code) in [
        ("prefix {if 1}bad{endif}", TypeMismatch),
        ("{true * 2}", TypeMismatch),
        ("{t[1.0]}", TypeMismatch),
        ("{1 =~ /1/}", TypeMismatch),
        ("{1/0}", DivisionByZero),
        ("{1.0%-0.0}", DivisionByZero),
        ("{1%0}", DivisionByZero),
        ("{1e308*10}", NumericRange),
        ("{inf}", NumericRange),
        ("{random(2,1)}", NumericRange),
        ("{random(2.0,1)}", NumericRange),
        ("{random(-1e308,1e308)}", NumericRange),
        ("{random(true,1)}", TypeMismatch),
        ("{filament_change(-1)}", InvalidIndex),
    ] {
        let err = compile(s).unwrap().evaluate(&ctx).unwrap_err();
        assert_eq!(err.code, code, "{s} → {err}");
        assert!(!err.span.range().is_empty());
    }
}

#[test]
fn compile_limits_bound_untrusted_input() {
    for s in [
        "x".repeat((1 << 20) + 1),
        "{1}".repeat(50_001),
        "{if true}".repeat(65),
        format!("{{{}1}}", "-".repeat(1024)),
        format!("{{{}1{}}}", "(".repeat(128), ")".repeat(128)),
        format!("{{{}1{}}}", "int(".repeat(128), ")".repeat(128)),
        format!("{{{}1{}}}", "t[".repeat(128), "]".repeat(128)),
        r#"{"a" =~ /a/}"#.repeat(65),
    ] {
        assert_eq!(compile(&s).unwrap_err().code, ErrorCode::Limit);
    }
}

#[test]
fn long_left_associative_chains_do_not_recurse_during_evaluation_or_drop() {
    let source = format!("{{{}1}}", "1+".repeat(12_000));
    let t = compile(&source).unwrap();
    assert_eq!(t.evaluate(&Context::default()).unwrap().output, "12001");
}

#[test]
fn evaluation_budgets_are_independent_and_include_inactive_work() {
    let ctx = Context::default();
    let t = compile(r#"π{if false}{"a"+"b"}{endif}"#)
        .unwrap()
        .bind(&ctx.schema())
        .unwrap()
        .project(&ctx)
        .unwrap();
    let accepted = EvalOptions {
        max_output_bytes: 2,
        max_string_bytes: 4,
        ..Default::default()
    };
    let result = t.evaluate_with(accepted).unwrap();
    assert_eq!(result.output, "π");
    for options in [
        EvalOptions {
            max_output_bytes: 1,
            ..accepted
        },
        EvalOptions {
            max_string_bytes: 3,
            ..accepted
        },
        EvalOptions {
            max_steps: result.steps - 1,
            ..accepted
        },
    ] {
        assert_eq!(t.evaluate_with(options).unwrap_err().code, ErrorCode::Limit);
    }
}

fn check_source(s: &str) {
    match compile(s).and_then(|t| {
        // White space before the first block belongs to none.
        let is_space = |c: char| c.is_ascii_whitespace() || c == '\x0b';
        let mut start = (s.len() - s.trim_start_matches(is_space).len()) as u32;
        for node in t.nodes() {
            assert_eq!(node.span.start, start);
            assert!(s.get(node.span.range()).is_some());
            start = node.span.end;
        }
        assert_eq!(start as usize, s.len());
        for expr in t.expressions() {
            assert!(s.get(expr.span.range()).is_some());
        }
        t.evaluate(&Context::default())
    }) {
        Ok(result) => assert!(result.output.len() <= EvalOptions::default().max_output_bytes),
        Err(e) => assert!(s.get(e.span.range()).is_some(), "{s:?}: {e}"),
    }
}

#[test]
fn truncated_realistic_inputs_never_panic() {
    for source in [
        include_str!("fixtures/dual.gcode"),
        include_str!("fixtures/single.gcode"),
    ] {
        for (i, _) in source.char_indices() {
            check_source(&source[..i]);
        }
    }
}

proptest! {
    #[test]
    fn arbitrary_utf8_has_valid_spans(chars in prop::collection::vec(any::<char>(),0..256)) {
        check_source(&chars.into_iter().collect::<String>());
    }
    #[test]
    fn malformed_directives_have_valid_spans(chars in prop::collection::vec(
        prop::sample::select("[]{}}{()ifels_012+*-=/!%?:.,\"\\ \nλ✲".chars().collect::<Vec<_>>()),0..128)) {
        let body = chars.into_iter().collect::<String>();
        check_source(&format!("{{{body}}}"));
        check_source(&format!("; [t[{body}]]"));
    }
    #[test]
    fn generated_arithmetic_preserves_precedence(a in -1000..1000i32,b in -1000..1000i32,c in -1000..1000i32) {
        let source = format!("{{{a}+{b}*{c}}}");
        let result = compile(&source).unwrap().evaluate(&Context::default()).unwrap();
        prop_assert_eq!(result.output,(a+b*c).to_string());
    }
}
