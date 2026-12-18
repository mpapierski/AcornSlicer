//! Optional local corpus checks. Only the test target depends on the compiler.
//! Vendor source texts are never copied into the repository.
use gcode_template::{Context, Dialect, EvalOptions, Template};
use profiles::Registry;
use slicer::Fingerprint;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

#[test]
fn projected_template_inputs_work_with_pipeline_fingerprints() {
    let template = Template::compile("M104 S{temp[1]}", Dialect::BambuStudio).unwrap();
    let mut ctx = Context::default();
    ctx.set_array("temp", [210, 230]).unwrap();
    let bound = template.bind(&ctx.schema()).unwrap();
    let key = |ctx: &Context| Fingerprint::of(&(bound.project(ctx).unwrap(), EvalOptions::default()));
    let initial = key(&ctx);
    ctx.set_array("temp", [215, 230]).unwrap();
    ctx.set("wall_count", 3);
    assert_eq!(key(&ctx), initial);
    ctx.set_array("temp", [215, 235]).unwrap();
    assert_ne!(key(&ctx), initial);
    ctx.set_array("temp", [215, 230]).unwrap();
    assert_eq!(key(&ctx), initial);
}

#[test]
fn installed_bambu_procedures_compile() {
    let supplied = std::env::var_os("SLICER_BBL_MANIFEST");
    let path = supplied
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into());
    if supplied.is_none() && !path.is_file() {
        eprintln!("No installed BBL manifest, skipping local corpus");
        return;
    }
    let mut registry = Registry::default();
    registry.import_manifest(&path).unwrap();
    // Group after inheritance and includes, exactly as received by an application.
    let mut unique = BTreeMap::<Arc<str>, String>::new();
    let mut instances = 0;
    for (id, meta) in registry
        .printers
        .iter()
        .map(|(id, p)| (id, &p.meta))
        .chain(registry.materials.iter().map(|(id, p)| (id, &p.meta)))
        .chain(registry.processes.iter().map(|(id, p)| (id, &p.meta)))
    {
        for (hook, body) in &meta.procedures {
            instances += 1;
            unique
                .entry(body.clone())
                .or_insert_with(|| format!("{} / {hook}", id.name));
        }
    }
    assert!(instances > 0, "No templates loaded: {:?}", registry.diagnostics);
    let mut errors = vec![];
    let mut count = 0;
    for (source, name) in &unique {
        match Template::compile(source.clone(), Dialect::BambuStudio) {
            Err(e) => {
                let (line, col) = e.span.line_column(source).unwrap();
                errors.push(format!("{name} [{line},{col}] {e}"));
            }
            Ok(program) => {
                assert!(std::ptr::eq(source.as_ptr(), program.source().as_ptr()));
                count += 1;
            }
        }
    }
    eprintln!(
        "Compiled {count}/{} distinct Bambu templates from {instances} procedures",
        unique.len()
    );
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    for model in ["Bambu Lab H2C 0.4 nozzle", "Bambu Lab X1 Carbon 0.4 nozzle"] {
        if let Some((_, printer)) = registry.printers.iter().find(|(id, _)| &*id.name == model) {
            for hook in ["machine_start_gcode", "machine_end_gcode", "layer_change_gcode"] {
                let program =
                    Template::compile(printer.meta.procedures[hook].clone(), Dialect::BambuStudio).unwrap();
                assert!(!program.dependencies().is_empty(), "{model} {hook}");
                if hook == "layer_change_gcode" {
                    let mut ctx = Context::default();
                    ctx.set("layer_num", 6);
                    ctx.set("total_layer_count", 42);
                    let result = program.evaluate(&ctx).unwrap();
                    assert!(result.output.lines().any(|line| line.trim() == "M73 L7"));
                    assert!(result.output.contains("7/42"));
                    eprintln!("Rendered {model} {hook}");
                }
            }
        }
    }
}
