//! Renders a cube on the bed with the real wgpu pipelines into an offscreen
//! texture, reads it back and writes `target/test-output/cube.png`.

use mesh::{Mesh, Plate};
use viewport::{CLEAR_COLOR, Gpu, OrbitCamera, Renderer, SceneView, render_offscreen, wgpu};

const W: u32 = 640;
const H: u32 = 480;

fn pixel(img: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * W + x) * 4) as usize;
    img[i..i + 4].try_into().unwrap()
}

fn write_png(path: &std::path::Path, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W, H);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

#[test]
fn render_cube_to_png() {
    let gpu = match Gpu::headless() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("skipping: {e}");
            return;
        }
    };
    let mut plate = Plate::new([200.0, 200.0]);
    let id = plate
        .add("cube", Mesh::cuboid([0.0; 3], [40.0; 3]))
        .expect("cube has triangles");

    let mut camera = OrbitCamera::for_bed(plate.bed_size);
    camera.frame(&plate.get(id).unwrap().world_bounds());
    camera.distance *= 1.6;

    let mut renderer = Renderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, 4);
    let scene = SceneView::prepare(&plate, Some(id));
    let img = render_offscreen(&gpu, &mut renderer, &camera, scene, W, H).unwrap();
    assert_eq!(img.len(), (W * H * 4) as usize);

    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-output/cube.png");
    write_png(&out, &img);
    eprintln!("wrote {}", out.display());

    // The camera looks at the cube's centre: the middle pixel is lit cube.
    let clear = CLEAR_COLOR.map(|c| (c * 255.0).round() as u8);
    let centre = pixel(&img, W / 2, H / 2);
    let differs = |p: [u8; 4]| (0..3).any(|i| p[i].abs_diff(clear[i]) > 8);
    assert!(differs(centre), "centre pixel {centre:?} is background");
    assert_eq!(centre[3], 255);
    // Selection highlight tints the cube orange: red dominates blue.
    assert!(centre[0] > centre[2], "centre {centre:?} not highlighted");

    // Several visible faces get different shading.
    let samples = [
        pixel(&img, W / 2 - 40, H / 2 - 60),
        pixel(&img, W / 2 - 60, H / 2 + 40),
        pixel(&img, W / 2 + 60, H / 2 + 40),
    ];
    let distinct = samples
        .iter()
        .filter(|&&p| differs(p))
        .map(|p| (p[0] as u32 + p[1] as u32 + p[2] as u32) / 8)
        .collect::<std::collections::BTreeSet<_>>();
    assert!(distinct.len() >= 2, "faces not shaded differently: {samples:?}");

    // The camera is close, so the corners show background or bed, not cube.
    let corner = pixel(&img, 2, 2);
    assert!(corner[0] < 120 && corner[2] < 120, "corner {corner:?}");

    // Same image twice: deterministic.
    let again = render_offscreen(&gpu, &mut renderer, &camera, scene, W, H).unwrap();
    assert_eq!(img, again);
}

#[test]
fn hidden_object_is_not_drawn() {
    let Ok(gpu) = Gpu::headless() else { return };
    let mut plate = Plate::new([200.0, 200.0]);
    let id = plate.add("cube", Mesh::cuboid([0.0; 3], [40.0; 3])).unwrap();
    let mut camera = OrbitCamera::default();
    camera.frame(&plate.get(id).unwrap().world_bounds());
    camera.pitch = 89f32.to_radians();
    let mut renderer = Renderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, 1);
    let shown = render_offscreen(&gpu, &mut renderer, &camera, SceneView::prepare(&plate, None), W, H).unwrap();
    plate.set_visible(id, false);
    let hidden = render_offscreen(&gpu, &mut renderer, &camera, SceneView::prepare(&plate, None), W, H).unwrap();
    assert_ne!(pixel(&shown, W / 2, H / 2), pixel(&hidden, W / 2, H / 2));
}

#[test]
fn render_sliced_preview_to_png() {
    use mesh::{SliceSettings, slice_plate};
    use viewport::{PreviewView, ViewMode, build_preview, preview_vertex_budget};

    let Ok(gpu) = Gpu::headless() else { return };
    let mut plate = Plate::new([200.0, 200.0]);
    let id = plate.add("cube", Mesh::cuboid([0.0; 3], [40.0; 3])).unwrap();
    let sliced = slice_plate(&plate, &SliceSettings::default());
    assert_eq!(sliced.layers.len(), 200);

    let mut camera = OrbitCamera::for_bed(plate.bed_size);
    camera.frame(&plate.get(id).unwrap().world_bounds());
    camera.distance *= 1.6;
    let mut renderer = Renderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, 4);
    let mesh = build_preview(&sliced, preview_vertex_budget());
    assert_eq!((mesh.layer_count(), mesh.dropped_layers()), (200, 0));
    renderer.upload_preview(&gpu.device, mesh, 1);
    assert_eq!(renderer.preview_generation(), Some(1));
    let render = |renderer: &mut Renderer, top_layer: usize, generation: u64| {
        let scene = SceneView {
            plate: &plate,
            area: None,
            selected: None,
            mode: ViewMode::Preview(PreviewView {
                generation,
                top_layer,
            }),
        };
        render_offscreen(&gpu, renderer, &camera, scene, W, H).unwrap()
    };

    let full = render(&mut renderer, 199, 1);
    let half = render(&mut renderer, 99, 1);
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-output");
    write_png(&out.join("preview_full.png"), &full);
    write_png(&out.join("preview_half.png"), &half);

    // Full stack looks like the cube: the centre is covered.
    let clear = CLEAR_COLOR.map(|c| (c * 255.0).round() as u8);
    let is_bg = |p: [u8; 4]| (0..3).all(|i| p[i].abs_diff(clear[i]) <= 8);
    assert!(!is_bg(pixel(&full, W / 2, H / 2)));

    // Half the layers: the upper half of the cube is gone, so a large part
    // of the image changes (to bed or background behind it).
    let differs = |a: [u8; 4], b: [u8; 4]| (0..3).any(|i| a[i].abs_diff(b[i]) > 24);
    let changed = (0..H)
        .flat_map(|y| (0..W).map(move |x| (x, y)))
        .filter(|&(x, y)| differs(pixel(&full, x, y), pixel(&half, x, y)))
        .count();
    assert!(changed > 10_000, "only {changed} pixels changed");
    // Below the cut the walls are still drawn.
    assert!(!is_bg(pixel(&half, W / 2, H / 2 + 120)));

    // The top layer is drawn in the orange highlight.
    let orange = (0..H)
        .flat_map(|y| (0..W).map(move |x| (x, y)))
        .map(|(x, y)| pixel(&half, x, y))
        .filter(|p| p[0] > 150 && p[1] > 70 && p[2] < 90 && p[0] > p[2] + 80)
        .count();
    assert!(orange > 200, "highlighted layer not visible ({orange} px)");

    // A generation that was never uploaded draws no layers at all: only the
    // bed, which looks the same with the slices cleared.
    // Uploading on another thread and handing the buffers over gives the
    // same image.
    let device = gpu.device.clone();
    let built = build_preview(&sliced, usize::MAX);
    let buffers = std::thread::spawn(move || built.upload(&device)).join().unwrap();
    renderer.set_preview(buffers, 7);
    assert_eq!(render(&mut renderer, 199, 7), full);

    let stale = render(&mut renderer, 199, 2);
    renderer.clear_preview();
    let cleared = render(&mut renderer, 199, 7);
    assert_eq!(stale, cleared);
    assert_ne!(stale, full);
}

#[test]
fn inspect_fdm_paths() {
    use std::sync::atomic::AtomicBool;
    use viewport::{ColorMode, Feature, Inspection, PathCache, PreviewView, ViewMode};
    let gpu = match Gpu::headless() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("skipping path render: {e}");
            return;
        }
    };
    let mut plate = Plate::default();
    let mut block = Mesh::cuboid([0.; 3], [32., 22., 8.]);
    let hole = Mesh::cuboid([5., 5., 0.], [15., 17., 8.]);
    for t in hole.positions.as_chunks::<3>().0 {
        block.push_triangle(t[2], t[1], t[0]);
    }
    let id = plate.add("block", block).unwrap();
    let s = slicer::Slicer::default();
    let cancel = AtomicBool::new(false);
    let r = s
        .slice(
            s.plan(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
            ),
            &cancel,
        )
        .unwrap();
    let cache = PathCache::default();
    let preview = cache.upload(&r, &gpu.device, 1 << 24, &cancel).unwrap();
    let top = preview.layer_count() - 1;
    assert_eq!(preview.move_count(), r.machine.print.moves.len());
    let mut camera = OrbitCamera::default();
    camera.frame(&plate.get(id).unwrap().world_bounds());
    camera.pitch = 75f32.to_radians();
    let mut renderer = Renderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, 4);
    let _ = renderer.set_preview(preview, 1);
    let view = PreviewView {
        generation: 1,
        top_layer: top,
    };
    let mut render = |mode| {
        render_offscreen(
            &gpu,
            &mut renderer,
            &camera,
            SceneView {
                plate: &plate,
                area: None,
                selected: None,
                mode,
            },
            W,
            H,
        )
        .unwrap()
    };
    let full = render(ViewMode::Preview(view));
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-output");
    write_png(&out.join("paths.png"), &full);
    let walls = render(ViewMode::Inspect(
        view,
        Inspection {
            id,
            feature: Feature::Walls,
        },
    ));
    let mut inspect = |feature, top_layer| {
        render(ViewMode::Inspect(
            PreviewView { top_layer, ..view },
            Inspection { id, feature },
        ))
    };
    let fill = inspect(Feature::Infill, top / 2);
    let joined = inspect(Feature::ConnectedInfill, top / 2);
    assert!(joined != fill, "turns should be visible in connected infill");
    let top_skin = inspect(Feature::TopSkin, top);
    let bottom_skin = inspect(Feature::BottomSkin, 0);
    let empty = inspect(Feature::Infill, top);
    assert_eq!(empty, inspect(Feature::ConnectedInfill, top));
    assert!(joined != empty);
    assert_eq!(empty, inspect(Feature::TopSkin, top / 2));
    assert_eq!(empty, inspect(Feature::BottomSkin, top));
    for (feature, layer) in [
        (Feature::TopMask, top),
        (Feature::BottomMask, 0),
        (Feature::TopArea, top),
        (Feature::BottomArea, 0),
        (Feature::SparseArea, top / 2),
    ] {
        assert!(inspect(feature, layer) != empty, "{feature:?}");
    }
    let blue = |img: &[u8]| {
        img.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[2].saturating_sub(p[0]) > 50)
            .count()
    };
    let orange = |img: &[u8]| {
        img.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0].saturating_sub(p[2]) > 50)
            .count()
    };
    let green = |img: &[u8]| {
        img.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1].saturating_sub(p[0]) > 50 && p[1] > p[2])
            .count()
    };
    let purple = |img: &[u8]| {
        img.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[2].saturating_sub(p[1]) > 40 && p[0] > p[1])
            .count()
    };
    assert!(green(&full) > 200 && orange(&full) > 200);
    assert!(green(&top_skin) > 200 && purple(&top_skin) == 0);
    assert!(purple(&bottom_skin) > 200 && green(&bottom_skin) == 0);
    assert!(blue(&fill) > 200 && orange(&fill) == 0);
    assert!(orange(&walls) > 200 && blue(&walls) == 0);
    let mut play = |current: usize, show_travel| {
        render(ViewMode::Playback {
            view: PreviewView { top_layer: r.machine.print.moves[current].layer.0, ..view },
            current,
            show_travel,
            color: ColorMode::Feature,
        })
    };
    let mid = r.machine.print.moves.len() / 2;
    let history = play(mid, true);
    assert!(history != play(mid, false));
    assert!(history != play(mid - 1, true));
    assert!(play(0, true) != empty);
    // The E-only row and the following travel must address the same
    // highlighted segment, even though only one has XYZ coordinates.
    let retract = r.gcode.as_str().lines().position(|l| l.starts_with("G1 E-")).unwrap();
    let target = r.gcode.move_for_line(retract).unwrap();
    let travel = play(target, true);
    assert!(travel == play(r.gcode.move_for_line(retract + 1).unwrap(), true));
    assert!(travel != play(target - 1, true));
    write_png(&out.join("motion.png"), &history);
    let mut previous = full.clone();
    for (mode, file) in [
        (ColorMode::Requested, "requested.png"),
        (ColorMode::Speed, "speed.png"),
        (ColorMode::Flow, "flow.png"),
        (ColorMode::Extrusion, "extrusion.png"),
    ] {
        let all = render(ViewMode::Colored(view, mode));
        assert!(all != previous && all != full && all != empty);
        let half = render(ViewMode::Colored(PreviewView { top_layer: top / 2, ..view }, mode));
        assert!(half != all && half != empty);
        let moves = render(ViewMode::Playback {
            view: PreviewView { top_layer: r.machine.print.moves[mid].layer.0, ..view },
            current: mid,
            show_travel: true,
            color: mode,
        });
        assert!(moves != history && moves != half && moves != empty);
        write_png(&out.join(file), &half);
        previous = all;
    }
    assert!(full == render(ViewMode::Preview(view)), "returning to Layers must restore the full preview");
    let too_small = cache.upload(&r, &gpu.device, 2, &cancel).unwrap();
    assert_eq!(too_small.layer_count(), 0);
    assert_eq!(too_small.move_count(), 0);
    assert_eq!(too_small.dropped_layers(), r.layers.len());
}


#[test]
fn metric_layers_follow_machine_edits_and_ignore_object_visit_order() {
    use std::sync::atomic::AtomicBool;
    use viewport::{ColorMode, PathCache, PreviewView, ViewMode};

    let Ok(gpu) = Gpu::headless() else {
        eprintln!("skipping metric layers without an adapter");
        return;
    };
    let mut plate = Plate::default();
    let first = plate.add("first", Mesh::cuboid([0.; 3], [22., 18., 5.])).unwrap();
    let second = plate.duplicate(first).unwrap();
    plate.get_mut(first).unwrap().offset = [84., 101., 0.];
    plate.get_mut(second).unwrap().offset = [113., 101., 0.];
    let mut camera = OrbitCamera::default();
    camera.frame(&mesh::Aabb::new([84., 101., 0.], [135., 119., 5.]));
    camera.pitch = 70f32.to_radians();
    let s = slicer::Slicer::default();
    let cancel = AtomicBool::new(false);
    let mut renderer = Renderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, 4);
    let cache = PathCache::default();
    let mut render = |generation, options, mode| {
        let plan = s.plan_with(&plate, Default::default(), Default::default(), &Default::default(), options);
        let r = s.slice(plan, &cancel).unwrap();
        let preview = cache.upload(&r, &gpu.device, 1 << 24, &cancel).unwrap();
        assert_eq!(preview.move_count(), r.machine.print.moves.len());
        let _ = renderer.set_preview(preview, generation);
        let view = PreviewView { generation, top_layer: 10 };
        render_offscreen(&gpu, &mut renderer, &camera, SceneView {
            plate: &plate, area: None, selected: None, mode: ViewMode::Colored(view, mode)
        }, W, H).unwrap()
    };
    let mut options = slicer::Planning::default();
    let initial = render(1, options, ColorMode::Speed);
    options.machine.speed.infill_mm_s = slicer::Speed::new(10);
    let slower = render(2, options, ColorMode::Speed);
    assert!(initial != slower, "cached geometry must receive updated colors");
    let requested = render(3, options, ColorMode::Requested);
    assert!(requested != slower);
    options.profile.axes.acceleration_mm_s2 = [70, 70, 20];
    let low_accel = render(4, options, ColorMode::Speed);
    assert!(slower != low_accel);
    assert!(requested == render(5, options, ColorMode::Requested));
    options.machine.retraction.speed_mm_s = 15;
    assert!(low_accel == render(6, options, ColorMode::Speed));
    options.gcode = slicer::GcodeStyle::Annotated;
    assert!(low_accel == render(7, options, ColorMode::Speed));
    options.sequence = slicer::Sequence::ByObject;
    // Some strokes run the other way, which can move the edge of a pixel on some GPUs.
    let by_object = render(8, options, ColorMode::Requested);
    let moved = requested.chunks(4).zip(by_object.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(moved < 8, "the same layers must appear on both objects: {moved} pixels differ");
    let extrusion = render(9, options, ColorMode::Extrusion);
    options.machine.extrusion.filament_diameter_nm = 2_850_000;
    assert!(extrusion == render(10, options, ColorMode::Extrusion),
        "a common filament area cancels in the normalized extrusion colors");
}

#[test]
fn same_bed_shows_active_constraints_and_clears_them_on_switch() {
    let Ok(gpu) = Gpu::headless() else { return };
    let plate = Plate::new([200.0, 200.0]);
    let camera = OrbitCamera::for_bed(plate.bed_size);
    let mut renderer = Renderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, 4);
    let mut render = |area| {
        let scene = SceneView { area, ..SceneView::prepare(&plate, None) };
        render_offscreen(&gpu, &mut renderer, &camera, scene, W, H).unwrap()
    };
    let plain = render(None);
    let area = slicer::PrintArea {
        excluded: vec![vec![[0,0],[35_000,0],[35_000,40_000],[0,40_000]]],
        ..Default::default()
    };
    let excluded = render(Some(&area));
    assert!(plain != excluded);
    let restricted = slicer::PrintArea {
        reach: vec![[25_000,0],[200_000,0],[200_000,200_000],[25_000,200_000]],
        ..area.clone()
    };
    let reach = render(Some(&restricted));
    assert!(reach != excluded);
    assert!(plain == render(None));
}

/// The result of a stage stands where its object does, or on the plate.
#[test]
fn a_picture_is_drawn_in_place_of_the_paths() {
    use slicer::{Drawing, Look, Shape};
    use std::sync::atomic::AtomicBool;
    use viewport::{Picture, PreviewView, ViewMode};
    let Ok(gpu) = Gpu::headless() else { return };
    let plate = Plate::new([100.; 2]);
    let mut camera = OrbitCamera::for_bed(plate.bed_size);
    camera.pitch = 89f32.to_radians();
    let mut renderer = Renderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, 4);
    let span = mesh::LayerSpan { bottom: 0.2, top: 0.4 };
    let square = vec![[-4., -4.], [4., -4.], [4., 4.], [-4., 4.]];
    let picture = |on_plate, offset| {
        let mut drawing = Drawing::default();
        drawing.on_plate = on_plate;
        drawing.shapes.push((Look::Top, Shape::Ring(square.clone())));
        drawing.shapes.push((Look::OuterWall, Shape::Line { points: vec![[-4., 0.], [4., 0.]], width: 2. }));
        Picture::upload(&drawing, offset, 1, span, &gpu.device, &AtomicBool::new(false))
    };
    let mut render = |picture, mode| {
        let old = renderer.set_picture(picture);
        let scene = SceneView { plate: &plate, area: None, selected: None, mode };
        (old.is_some(), render_offscreen(&gpu, &mut renderer, &camera, scene, W, H).unwrap())
    };
    let (_, empty) = render(None, ViewMode::Picture);
    // The middle of the drawing. The bed has an orange line of its own.
    let orange = |img: &[u8]| {
        let hits = (0..W * H).filter(|i| {
            let [p, bed] = [img, &empty].map(|img| pixel(img, i % W, i / W));
            p != bed && p[0].saturating_sub(p[2]) > 80
        });
        let all: Vec<_> = hits.map(|i| [i % W, i / W]).collect();
        let sum = all.iter().fold([0; 2], |sum, p| [sum[0] + p[0], sum[1] + p[1]]);
        (!all.is_empty()).then(|| sum.map(|v| v / all.len() as u32))
    };
    let (_, left) = render(picture(false, [30., 50.]), ViewMode::Picture);
    let (replaced, right) = render(picture(false, [70., 50.]), ViewMode::Picture);
    assert!(replaced);
    let [a, b] = [&left, &right].map(|img| orange(img).unwrap());
    assert!(b[0] > a[0] + 50, "{a:?} {b:?}");
    // The offset of an object is nothing to a drawing of the plate.
    let [(_, one), (_, other)] = [[30., 50.], [70., 50.]].map(|offset| render(picture(true, offset), ViewMode::Picture));
    assert_eq!(one, other);
    let view = PreviewView { generation: 1, top_layer: 1 };
    let (_, others) = render(picture(false, [30., 50.]), ViewMode::Preview(view));
    assert_eq!(orange(&others), None);
}
