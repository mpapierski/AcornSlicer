use gcode_template::{
    Access, BoundTemplate, Context, Dialect, ErrorCode, EvalOptions, Projected, ScalarType, Schema,
    Template, Type, Value,
    ast::{ExprKind, NodeKind, SymbolId},
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    thread,
};

fn hash(v: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}
fn compile(source: &str) -> Template {
    Template::compile(source, Dialect::BambuStudio).unwrap()
}
fn project(source: &str, ctx: &Context) -> Projected {
    compile(source)
        .bind(&ctx.schema())
        .unwrap()
        .project(ctx)
        .unwrap()
}

#[test]
fn shared_source_and_indexed_ast_are_inspectable() {
    let source: Arc<str> = "M109 S{t[0]+delta}\n".into();
    let t = Template::compile(source.clone(), Dialect::BambuStudio).unwrap();
    assert_eq!(t.source().as_ptr(), source.as_ptr());
    assert_eq!(t.dialect(), Dialect::BambuStudio);
    assert!(t.retained_bytes() >= source.len());
    assert_eq!(t.nodes().len(), 3);
    assert_eq!(&source[t.nodes()[0].span.range()], "M109 S");
    let NodeKind::Emit(root) = t.nodes()[1].kind else {
        panic!()
    };
    let expr = t.expressions()[root.0 as usize];
    assert_eq!(&source[expr.span.range()], "t[0]+delta");
    let ExprKind::Binary(_, a, b) = expr.kind else {
        panic!()
    };
    assert!(a.0 < root.0 && b.0 < root.0);
    assert_eq!(t.symbol(SymbolId(100)), None);
    assert_eq!(hash(&t), hash(&compile(&source)));
    assert_ne!(hash(&t), hash(&compile(source.trim())));
}

#[test]
fn access_paths_are_interned_even_in_unselected_blocks() {
    let t = compile("[t] {t} {t[0]} {t[0]} {if false}{t[tool]}{endif} [t_1]");
    let paths = t
        .dependencies()
        .iter()
        .map(|d| (t.symbol(d.symbol).unwrap(), d.access))
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        [
            ("t", Access::Direct),
            ("t", Access::Constant(0)),
            ("tool", Access::Direct),
            ("t", Access::Dynamic),
            ("t_1", Access::LegacySuffix)
        ]
    );
    let mut schema = Schema::default();
    schema.define("t", Type::Array(ScalarType::Float));
    let err = t.bind(&schema).unwrap_err();
    assert_eq!(err.code, ErrorCode::MissingVariable);
    assert_eq!(&t.source()[err.span.range()], "tool");
    schema.define("tool", Type::Scalar(ScalarType::Int));
    let bound = t.bind(&schema).unwrap();
    assert_eq!(bound.requirements()[0].access, Access::Current);
    assert_eq!(bound.requirements()[4].access, Access::Constant(1));
    assert_eq!(bound.requirements()[4].name.as_ref(), "t");
    assert!(bound.effects().reads_state);
}

#[test]
fn constant_index_projection_ignores_every_unrelated_input() {
    let mut ctx = Context::default();
    ctx.set_array("t", [200, 220]).unwrap();
    let bound = compile("{t[1]}").bind(&ctx.schema()).unwrap();
    let input = bound.project(&ctx).unwrap();
    ctx.set_array("t", [245, 220, 222]).unwrap();
    ctx.set("brand", "changed");
    ctx.state.active_filament = 2;
    ctx.state.seed = Some(42);
    assert_eq!(hash(&input), hash(&project("{t[1]}", &ctx)));
    ctx.set_array("t", [245, 221]).unwrap();
    let new = bound.project(&ctx).unwrap();
    assert_ne!(hash(&input), hash(&new));
    assert_eq!(input.evaluate().unwrap().output, "220");
    assert_eq!(new.evaluate().unwrap().output, "221");
    assert_eq!(new.evaluate().unwrap().final_filament, None);
    assert_ne!(
        hash(&(&new, EvalOptions::default())),
        hash(&(
            &new,
            EvalOptions {
                trace: true,
                ..Default::default()
            }
        ))
    );
}

#[test]
fn dynamic_indices_conservatively_depend_on_the_vector_and_index_expression() {
    let mut ctx = Context::default();
    ctx.set_array("t", [200, 220]).unwrap();
    ctx.set("i", 1);
    let bound = compile("{t[i]}").bind(&ctx.schema()).unwrap();
    let first = bound.project(&ctx).unwrap();
    ctx.set_array("t", [240, 220]).unwrap();
    let second = bound.project(&ctx).unwrap();
    assert_ne!(hash(&first), hash(&second));
    assert_eq!(
        first.evaluate().unwrap().output,
        second.evaluate().unwrap().output
    );
    ctx.set("i", 0);
    let third = bound.project(&ctx).unwrap();
    assert_ne!(hash(&second), hash(&third));
    assert_eq!(third.evaluate().unwrap().output, "240");
}

#[test]
fn implicit_arrays_project_one_entry_unless_a_template_can_change_it() {
    let mut ctx = Context::default();
    ctx.set_array("t", [200, 220]).unwrap();
    let read = compile("{t}").bind(&ctx.schema()).unwrap();
    let write = compile("{filament_change(1)}{t}")
        .bind(&ctx.schema())
        .unwrap();
    assert!(read.effects().reads_state && !read.effects().writes_state);
    assert!(write.effects().reads_state && write.effects().writes_state);
    let a = read.project(&ctx).unwrap();
    let b = write.project(&ctx).unwrap();
    ctx.set_array("t", [200, 240]).unwrap();
    assert_eq!(hash(&a), hash(&read.project(&ctx).unwrap()));
    assert_ne!(hash(&b), hash(&write.project(&ctx).unwrap()));
    ctx.state.active_filament = 1;
    assert_ne!(hash(&a), hash(&read.project(&ctx).unwrap()));
    assert_eq!(
        read.project(&ctx).unwrap().evaluate().unwrap().output,
        "240"
    );
}

#[test]
fn explicit_clock_and_seed_influence_only_templates_that_use_them() {
    let mut ctx = Context::default();
    ctx.set("timestamp", "noon");
    let t = compile("[timestamp]{random(1,2)}");
    assert!(t.effects().uses_clock && t.effects().uses_randomness);
    let bound = t.bind(&ctx.schema()).unwrap();
    let before = hash(&bound.project(&ctx).unwrap());
    ctx.state.seed = Some(1);
    let seeded = hash(&bound.project(&ctx).unwrap());
    assert_ne!(before, seeded);
    ctx.set("timestamp", "evening");
    assert_ne!(seeded, hash(&bound.project(&ctx).unwrap()));
}

#[test]
fn schema_errors_and_invalid_replacements_are_explicit() {
    let mut ctx = Context::default();
    ctx.set("t", 10);
    assert_eq!(
        compile("{t[0]}").bind(&ctx.schema()).unwrap_err().code,
        ErrorCode::TypeMismatch
    );
    let bound = compile("{t}").bind(&ctx.schema()).unwrap();
    assert_eq!(
        bound.project(&Context::default()).unwrap_err().code,
        ErrorCode::MissingVariable
    );
    assert_eq!(
        ctx.set_array("t", Vec::<i32>::new()).unwrap_err().code,
        ErrorCode::InvalidIndex
    );
    assert_eq!(
        ctx.set_array("t", [Value::Int(1), Value::Float(1.)])
            .unwrap_err()
            .code,
        ErrorCode::TypeMismatch
    );
    assert_eq!(
        bound.project(&ctx).unwrap().evaluate().unwrap().output,
        "10"
    );
    ctx.set("t", 10.0);
    assert_eq!(
        bound.project(&ctx).unwrap_err().code,
        ErrorCode::TypeMismatch
    );
}

#[test]
fn one_bound_program_can_be_shared_across_workers() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Template>();
    send_sync::<BoundTemplate>();
    send_sync::<Projected>();
    let mut schema = Schema::default();
    schema.define("layer", Type::Scalar(ScalarType::Int));
    let bound = compile("L{layer+1}").bind(&schema).unwrap();
    thread::scope(|s| {
        let handles = (0..8)
            .map(|i| {
                let bound = &bound;
                s.spawn(move || {
                    let mut ctx = Context::default();
                    ctx.set("layer", i);
                    bound.project(&ctx).unwrap().evaluate().unwrap().output
                })
            })
            .collect::<Vec<_>>();
        for (i, h) in handles.into_iter().enumerate() {
            assert_eq!(h.join().unwrap(), format!("L{}", i + 1));
        }
    });
}
