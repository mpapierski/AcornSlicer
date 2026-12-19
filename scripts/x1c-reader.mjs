// Generate a standalone, offline reader check. See README for the pinned
// development-only packages. No input text is interpolated as HTML or JS.
import { readFileSync } from 'node:fs';

const [local, comparison, studio] = process.argv.slice(2);
if (!studio) throw Error('Expected local.gcode, comparison.json and Studio plate G-code');
const encoded = file => readFileSync(file).toString('base64');
const moduleURL = source => 'data:text/javascript;base64,' + Buffer.from(source).toString('base64');
const source = name => readFileSync('target/x1c/reader/node_modules/' + name, 'utf8');
const core = moduleURL(source('three/build/three.core.min.js'));
const imports = {
    three: moduleURL(source('three/build/three.module.min.js').replaceAll('./three.core.min.js', core)),
    'gcode-preview': moduleURL(source('gcode-preview/dist/gcode-preview.es.js')),
};
const { viewer, deposition, endpoint_bounds_mm, retractions } = JSON.parse(readFileSync(comparison)).ours;
const expected = Buffer.from(JSON.stringify({
    layers: viewer.layers, deposition, endpoint_bounds_mm, retractions,
})).toString('base64');

async function inspect(input, reference, expected) {
    const status = document.querySelector('h2');
    const decode = s => new TextDecoder().decode(Uint8Array.from(atob(s), c => c.charCodeAt(0)));
    const check = (condition, metric) => {
        if (!condition) throw Error('Mismatch in ' + metric);
    };
    try {
        const { GCodePreview } = await import('gcode-preview');
        const reader = new GCodePreview({
            canvas: document.querySelector('canvas'), buildVolume: {x: 256, y: 256, z: 256},
            minLayerThreshold: 0, renderTravel: false, backgroundColor: 0x121a25,
            extrusionColor: 0x49d5b9, topLayerColor: 0xf3bd64, lineHeight: 0.2,
        });
        async function read(text) {
            reader.clear();
            await reader.processGCodeStream(text, { render: false });
            const job = reader.job;
            // Keep both ends. Two paths may have travel between them.
            const xyz = [];
            let length = 0;
            for (const path of job.extrusions) {
                const v = path.vertices;
                for (let i = 3; i < v.length; i += 3) {
                    const [x,y,z,u,w,h] = v.slice(i-3,i+3);
                    length += Math.hypot(u-x,w-y,h-z);
                    xyz.push(x,y,z,u,w,h);
                }
            }
            const {min, max} = job.boundingBox;
            return {xyz, length, layers: job.layers.map(l => l.z),
                bounds: [min, max].map(p => [p.x,p.y,p.z]),
                e: job.stats.extrusionDistance, retracts: job.stats.retractions};
        }
        const file = decode(input);
        const plan = JSON.parse(decode(expected));
        const first = file.indexOf('; CHANGE_LAYER\n');
        const start = file.lastIndexOf('G21\nG90\nM83\n', first);
        const end = file.lastIndexOf('; FEATURE: Custom\n');
        check(start >= 0 && first > start && end > first, 'model boundaries');
        const ref = await read(decode(reference));
        const full = await read(file);
        // Keep the purge-to-model transfer to initialize position and modes.
        const body = await read(file.slice(start, end));
        const delta = full.xyz.length - body.xyz.length;
        check(delta >= 0 && body.xyz.every((v,i) => v === full.xyz[delta+i]), 'full-file model coordinates');
        check(body.layers.length === plan.layers, 'model layers');
        check(body.xyz.length === 6 * plan.deposition.segments, 'deposition count');
        check(Math.abs(body.length-plan.deposition.path_mm) < 1e-5, 'path length');
        check(Math.abs(body.e-plan.deposition.filament_mm) < 1e-5, 'filament');
        check(JSON.stringify(body.bounds) === JSON.stringify(plan.endpoint_bounds_mm), 'bounds');
        const approach = file.slice(start,first).split('\n').filter(l => l.startsWith('G1 E-')).length;
        check(body.retracts === plan.retractions + approach, 'retractions');
        const extra = full.layers.filter(z => !body.layers.includes(z));
        document.querySelector('p').textContent =
            body.layers.length + ' model layers · ' + body.xyz.length/6 + ' deposits · ' +
            (body.length/1000).toFixed(3) + ' m of paths · ' + body.e.toFixed(3) + ' mm of filament';
        document.querySelector('small').textContent =
            'Full file planes · Local ' + full.layers.length + ' · Studio ' + ref.layers.length +
            (extra.length ? ' · Additional local Z (mm) ' + extra.join(', ') : '');
        status.textContent = 'Model paths verified in GCode Preview';
        status.style.color = '#49d5b9';
        const scene = reader.sceneManager;
        const [low, high] = body.bounds;
        const [x,y,z] = low.map((v,i) => (v+high[i])/2);
        const [width,depth,height] = low.map((v,i) => high[i]-v);
        const size = Math.max(height + depth * 0.4, width * 0.75, depth);
        scene.controls.target.set(x, z, -y);
        scene.camera.position.set(x-size*1.25, z+size*1.36, -y+size*2.50);
        scene.controls.update();
        scene.render();
    } catch (e) {
        status.textContent = 'Reader check failed · ' + e.message.slice(0,200);
        status.style.color = '#ff827a';
    }
}

console.log(`<!doctype html><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' data:; style-src 'unsafe-inline'; connect-src 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>X1C · Independent model check</title>
<style>
body{background:#121a25;color:#eff4ff;font:16px/1.5 system-ui;margin:4vh auto;max-width:980px;padding:0 4vw}
canvas{width:100%;height:58vh;display:block;margin-top:1rem}
h2{font-size:clamp(22px,3vw,34px);line-height:1.2;margin:16px 0}
b{color:#f3bd64;font-size:13px;letter-spacing:1px}small{color:#acbfd5}p{margin:4px 0}
</style>
<b>X1 CARBON &nbsp; / &nbsp; OFFLINE INSPECTION ONLY &nbsp; / &nbsp; DO NOT PRINT</b>
<h2>Reading paths…</h2><p></p><small></small><canvas></canvas>
<script type="importmap">${JSON.stringify({ imports })}</script>
<script type="module">(${inspect})(${JSON.stringify(encoded(local))},${JSON.stringify(encoded(studio))},${JSON.stringify(expected)})</script>`);
