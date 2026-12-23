use gcode_template::{
    Context, Dialect, ErrorCode, EvalOptions, EvalScratch, Evaluation, Template, Value,
};

fn compile(source: &str) -> Template {
    Template::compile(source, Dialect::BambuStudio).unwrap()
}
fn render(source: &str) -> String {
    compile(source)
        .evaluate(&Context::default())
        .unwrap()
        .output
}
fn trace(source: &str, ctx: &Context) -> Evaluation {
    compile(source)
        .bind(&ctx.schema())
        .unwrap()
        .project(ctx)
        .unwrap()
        .evaluate_with(EvalOptions {
            trace: true,
            ..Default::default()
        })
        .unwrap()
}

#[test]
fn layer_template() {
    let mut ctx = Context::default();
    ctx.set("layer_num", 6);
    ctx.set("total_layer_count", 42);
    ctx.set("layer_z", 1.4);
    let result = compile(include_str!("fixtures/layer.gcode"))
        .evaluate(&ctx)
        .unwrap();
    assert_eq!(
        result.output,
        "; layer 7 of 42\nM73 L7\n; path starts at Z1.4\n"
    );
    assert!(result.trace.is_none());
}

#[test]
fn single_nozzle_template() {
    let mut ctx = Context::default();
    ctx.set("bed_temperature_initial_layer_single", 65);
    ctx.set_array("filament_type", ["PETG HF"]).unwrap();
    ctx.set("spiral_mode", false);
    ctx.set("layer_num", 2);
    ctx.set("max_layer_z", 243.0);
    ctx.set_array("nozzle_temperature", [220, 245]).unwrap();
    ctx.set("current_extruder", 1);
    let result = compile(include_str!("fixtures/single.gcode"))
        .evaluate(&ctx)
        .unwrap();
    assert_eq!(
        result.output,
        "\
; Synthetic single-nozzle macro. Text expansion test only.
M140 S65
; reduced cooling
; next layer 3
; limit 245
; indexed 245
; label 0002
"
    );
}

#[test]
fn dual_nozzle_template() {
    let mut ctx = Context::default();
    ctx.set("initial_nozzle_id", 0);
    ctx.set("initial_filament_id", 1);
    ctx.set("curr_bed_type", "Textured PEI Plate");
    ctx.set_array("nozzle_diameter_at_nozzle_id", [0.2, 0.6])
        .unwrap();
    ctx.set_array("filament_map", [0, 3]).unwrap();
    ctx.set_array("nozzle_temperature_initial_layer", [220, 240])
        .unwrap();
    ctx.set_array("flush_speed", [2.4053, 12.0265]).unwrap();
    ctx.set("wipe_tower_center_pos_valid", false);
    ctx.set("tower_x", 80);
    ctx.set("tower_y", 90);
    ctx.set("max_layer_z", 15.8);
    let result = compile(include_str!("fixtures/dual.gcode"))
        .evaluate(&ctx)
        .unwrap();
    assert_eq!(
        result.output,
        "\
; Synthetic dual-nozzle macro. Text expansion test only.
; active nozzle 0, bed Textured PEI Plate
; textured
; small
M104 T1 S240
; tower disabled
; feed 300
; end Z16.2
"
    );
}

/// Studio's parser skips white space only before the first block.
#[test]
fn a_template_begins_with_its_first_visible_character() {
    let mut ctx = Context::default();
    ctx.set("n", 1);
    for (template, expected) in [
        (" \n\t\r\n\x0b; a  \n ", "; a  \n "),
        ("\n {if n == 1}  a{endif}  {n} \n", "  a  1 \n"),
        (" \n", ""),
    ] {
        assert_eq!(compile(template).evaluate(&ctx).unwrap().output, expected);
    }
}

#[test]
fn literal_text_and_comments_are_preserved_byte_for_byte() {
    assert_eq!(render(""), "");
    let text = "; zażółć 🚀\r\nM622 J1\r\nM623\r\n";
    assert_eq!(render(text), text);
    assert_eq!(render(r#"; {("]\"[{ż}") + 2}"#), r#"; ]\"[{ż}2"#);
    let mut ctx = Context::default();
    ctx.set("name", "{1+2}[another]");
    assert_eq!(
        compile("; [name]").evaluate(&ctx).unwrap().output,
        "; {1+2}[another]"
    );
}

#[test]
fn operators_follow_precedence_and_preserve_number_types() {
    assert_eq!(
        render("{-5 / 2} {5.0 / 2} {2 + 3 * 4} {8-2-1} {+7%4} {3.5%2}"),
        "-2 2.5 14 5 3 1.5"
    );
    assert_eq!(
        render("{.5 + 2e-2} {1000000.} {1e-5} {1.0 / 3}"),
        "0.52 1e+06 1e-05 0.333333"
    );
    assert_eq!(
        render("{false or true and not false ? 1 : 2} {false ? 0 : false ? 1 : 2}"),
        "1 2"
    );
    assert_eq!(
        render("{1<>2 && 2 != 3 && 1<=2 && 4>=3 && 1<2 && 4>0 || false}"),
        "true"
    );
    assert_eq!(
        render(r#"{0.1+0.2==0.3} {"a" < "b"} {"T"+3}"#),
        "true true T3"
    );
}

#[test]
fn numeric_builtins_and_fixed_width_formatting() {
    assert_eq!(
        render("{int(-1.9)} {round(-2.5)} {floor(-1.1)} {ceil(-1.1)} {min(3,max(1,2.1))}"),
        "-1 -3 -2 -1 2.1"
    );
    assert_eq!(
        render("{digits(3.6,3)}|{digits(2.125,7,3)}|{zdigits(-2,4)}|{zdigits(2.5,6,2)}"),
        "  4|  2.125|-002|002.50"
    );
}

#[test]
fn integers_have_32_bits_like_studios() {
    assert_eq!(
        render("{100000*100000} {2147483647+1} {-2147483647-2} {-(-2147483647-1)}"),
        "1410065408 -2147483648 2147483647 -2147483648"
    );
    // The command for a division of the processors that Studio's build is for.
    assert_eq!(
        render("{(-2147483647-1)/-1} {(-2147483647-1)%-1} {-7/2} {-7%3} {7/-2}"),
        "-2147483648 0 -3 -1 -3"
    );
    assert_eq!(
        render("{int(1e10)} {round(-3e9)} {floor(1e40)} {ceil(-1e40)} {digits(1e10,12)}"),
        "2147483647 -2147483648 2147483647 -2147483648   2147483647"
    );
    assert_eq!(render("{2147483647 + 1.0} {2147483647 < 2147483648.0}"), "2.14748e+09 true");
}

#[test]
fn only_the_old_form_shows_a_percentage() {
    let mut ctx = Context::default();
    ctx.set("density", Value::Percent(12.5));
    ctx.set_array("overlaps", [Value::Percent(15.), Value::Percent(1e6)]).unwrap();
    ctx.set("i", 1);
    let result = trace("[density] {density} {density/5} {\"at \"+density} {density < 13}", &ctx);
    assert_eq!(result.output, "12.5% 12.5 2.5 at 12.5 true");
    let result = trace("[overlaps] [overlaps_1] [overlaps[i]] {overlaps[1]} {overlaps}", &ctx);
    assert_eq!(result.output, "15% 1e+06% 1e+06% 1e+06 15");
    let reads = result.trace.unwrap().reads;
    assert_eq!(reads[0].value.to_string(), "15%");
}

#[test]
fn patterns_match_the_whole_string() {
    let t = compile(r#"{"ab" =~ /a|ab/}"#);
    assert_eq!(t.pattern(0), Some("/a|ab/"));
    assert_eq!(t.pattern(1), None);
    assert_eq!(t.evaluate(&Context::default()).unwrap().output, "true");
    let bad = Template::compile(r#"{"ax" =~ /a)|b(?:/}"#, Dialect::BambuStudio).unwrap_err();
    assert_eq!(bad.code, ErrorCode::InvalidPattern);
    assert_eq!(
        render(r#"{"PETG HF" =~ /PETG/} {"PLA" !~ /ABS|PETG/} {"a/b" =~ /a\/b/}"#),
        "false true true"
    );
    assert_eq!(render(r#"{"PETG HF" =~ /PLA|PETG.*/} {12/3}"#), "true 4");
}

#[test]
fn legacy_and_modern_references_use_the_bound_schema() {
    let mut ctx = Context::default();
    ctx.set_array("temp", [210, 230]).unwrap();
    ctx.state.active_filament = 1;
    ctx.set("flag", true);
    let template = compile("[temp_0] [temp] {temp} [temp[0]] {temp[0]} [flag] {flag}");
    assert_eq!(
        template.evaluate(&ctx).unwrap().output,
        "210 230 230 210 210 1 true"
    );
    let old = template.bind(&ctx.schema()).unwrap();
    ctx.set("temp_0", 40);
    assert_eq!(old.project(&ctx).unwrap_err().code, ErrorCode::TypeMismatch);
    assert_eq!(
        template.evaluate(&ctx).unwrap().output,
        "40 230 230 210 210 1 true"
    );
}

#[test]
fn out_of_range_indices_report_the_effective_element() {
    let mut ctx = Context::default();
    ctx.set_array("t", [205, 225]).unwrap();
    ctx.set("i", -1);
    let result = trace("{t[2]} {t[i]} [t_30]", &ctx);
    assert_eq!(result.output, "205 205 205");
    let trace = result.trace.unwrap();
    let reads: Vec<_> = trace
        .reads
        .iter()
        .map(|r| (&*r.name, r.requested_index, r.actual_index))
        .collect();
    assert_eq!(
        reads,
        [
            ("t", Some(2), Some(0)),
            ("i", None, None),
            ("t", Some(-1), Some(0)),
            ("t", Some(30), Some(0))
        ]
    );
    assert_eq!(
        compile("[t[i]]").evaluate(&ctx).unwrap_err().code,
        ErrorCode::InvalidIndex
    );
}

#[test]
fn trace_records_reads_decisions_and_only_emitted_ranges() {
    let source = "π\n{if use_b}A{a}{elsif true}B{use_b ? a : b}{else}C{endif}\n";
    let mut ctx = Context::default();
    ctx.set("use_b", false);
    ctx.set("a", 222);
    ctx.set("b", 77);
    let result = trace(source, &ctx);
    assert_eq!(result.output, "π\nB77\n");
    let t = result.trace.unwrap();
    assert_eq!(
        t.reads.iter().map(|r| &*r.name).collect::<Vec<_>>(),
        ["use_b", "a", "use_b", "a", "b"]
    );
    assert!(matches!(t.reads.last().unwrap().value, Value::Int(77)));
    assert_eq!(
        t.decisions
            .iter()
            .map(|d| (d.condition, d.selected))
            .collect::<Vec<_>>(),
        [
            (Some(false), false),
            (Some(true), true),
            (Some(false), true),
            (None, false)
        ]
    );
    assert_eq!(
        t.mappings
            .iter()
            .map(|m| &source[m.source.range()])
            .collect::<Vec<_>>(),
        ["π\n", "B", "{use_b ? a : b}", "\n"]
    );
    for byte in 0..result.output.len() {
        let mapping = t.mapping_at(byte).unwrap();
        assert!(mapping.output.range().contains(&byte));
    }
    assert!(t.mapping_at(result.output.len()).is_none());
    assert_eq!(t.decisions[0].span.line_column(source), Some((2, 1)));
}

#[test]
fn ternaries_in_elsif_conditions_follow_the_enclosing_block() {
    for (first, selected) in [("false", true), ("true", false)] {
        let source = format!("{{if {first}}}A{{elsif true ? true : false}}B{{endif}}");
        let result = trace(&source, &Context::default());
        let decisions = result.trace.unwrap().decisions;
        assert_eq!(decisions[1].selected, selected);
        assert_eq!(decisions[2].selected, selected);
    }
}

#[test]
fn inactive_expressions_are_evaluated_in_source_order() {
    for s in [
        "{if false}{1/0}{endif}",
        "{true ? 1 : 1/0}",
        "{false and 1/0 == 0}",
    ] {
        assert_eq!(
            compile(s).evaluate(&Context::default()).unwrap_err().code,
            ErrorCode::DivisionByZero
        );
    }
    assert_eq!(
        render("{if true}1{elsif true}2{else}3{endif}{if false}{if true}4{endif}{else}5{endif}"),
        "15"
    );
}

#[test]
fn state_is_explicit_local_and_replayable() {
    let mut ctx = Context::default();
    ctx.set_array("material", ["PLA", "ABS"]).unwrap();
    let t = compile("[material]{filament_change(1)}{material}");
    let result = t.evaluate(&ctx).unwrap();
    assert_eq!(result.output, "PLAABS");
    assert_eq!(result.final_filament, Some(1));
    assert_eq!(ctx.state.active_filament, 0);
    let random = compile("{random(10,99)} {random(0.0,1.0)}");
    assert_eq!(
        random.evaluate(&ctx).unwrap_err().code,
        ErrorCode::MissingSeed
    );
    ctx.state.seed = Some(42);
    let first = random.evaluate(&ctx).unwrap();
    let second = random.evaluate(&ctx).unwrap();
    assert_eq!(first.output, second.output);
    assert_eq!(first.next_seed, second.next_seed);
    assert_ne!(first.next_seed, ctx.state.seed);
    assert!(first.next_seed.is_some());
    let (a, b) = first.output.split_once(' ').unwrap();
    assert!((10..=99).contains(&a.parse::<i32>().unwrap()));
    assert!((0.0..=1.0).contains(&b.parse::<f64>().unwrap()));
}

#[test]
fn random_calls_share_one_seeded_generator_per_hook() {
    use rand::{Rng, RngExt, SeedableRng, rngs::SmallRng};

    let mut ctx = Context::default();
    ctx.state.seed = Some(42);
    let hook = compile("{random(-10,10)} {random(-10,10)}");
    for _ in 0..2 {
        let mut expected = SmallRng::seed_from_u64(ctx.state.seed.unwrap());
        let a = expected.random_range(-10..=10);
        let b = expected.random_range(-10..=10);
        let result = hook.evaluate(&ctx).unwrap();
        assert_eq!(result.output, format!("{a} {b}"));
        assert_eq!(result.next_seed, Some(expected.next_u64()));
        ctx.state.seed = result.next_seed;
    }
    assert_eq!(compile("G28").evaluate(&ctx).unwrap().next_seed, None);
}

#[test]
fn random_accepts_single_values_and_the_full_integer_range() {
    let mut ctx = Context::default();
    ctx.state.seed = Some(0);
    ctx.set("lo", i32::MIN);
    ctx.set("hi", i32::MAX);
    let result = compile("{random(3,3)} {random(2,2.0)} {random(lo,hi)}")
        .evaluate(&ctx)
        .unwrap();
    assert!(
        result
            .output
            .strip_prefix("3 2 ")
            .unwrap()
            .parse::<i32>()
            .is_ok()
    );
}

#[test]
fn scratch_resets_on_reuse_even_after_failure() {
    let mut scratch = EvalScratch::default();
    let ctx = Context::default();
    let inputs = compile("prefix {if true}ok{endif}")
        .bind(&ctx.schema())
        .unwrap()
        .project(&ctx)
        .unwrap();
    let tracing = EvalOptions {
        trace: true,
        ..Default::default()
    };
    let result = inputs.evaluate_into(&mut scratch, tracing).unwrap();
    assert_eq!(result.trace.as_ref().unwrap().decisions.len(), 1);
    let steps = result.steps;
    assert!(
        inputs
            .evaluate_into(
                &mut scratch,
                EvalOptions {
                    max_output_bytes: 7,
                    ..tracing
                }
            )
            .is_err()
    );
    let result = inputs
        .evaluate_into(&mut scratch, EvalOptions::default())
        .unwrap();
    assert_eq!(result.output, "prefix ok");
    assert!(result.trace.is_none());
    assert_eq!(result.steps, steps);
}
