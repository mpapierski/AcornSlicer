#!/usr/bin/env python3
"""List libslic3r sources from the tag's CMakeLists, minus the stubbed files."""
import re, sys
from pathlib import Path

STUBBED = {
    "Format/STEP.cpp", "Format/svg.cpp", "Format/AssimpImport.cpp", "Shape/TextShape.cpp",
    "TexturePainting.cpp", "TextureToColor/TextureToColor.cpp", "TextureToColor/ColorUtils.cpp",
    "ObjColorUtils.cpp", "LogSink.cpp",
    # CGAL's surface-mesh and mcut booleans: only cuts, emboss and negative parts call them.
    "MeshBoolean.cpp", "CutSurface.cpp",
    # Resin printing.
    "SLAPrint.cpp", "SLAPrintSteps.cpp", "Format/SL1.cpp",
}
text = Path(sys.argv[1]).read_text()
body = text[text.index("set(lisbslic3r_sources"):text.index("add_library(libslic3r STATIC")]
body = re.sub(r"#.*", "", body)
seen = []
for name in re.findall(r"[\w./]+\.(?:cpp|mm)\b", body):
    if name not in STUBBED and name not in seen and not name.startswith("SLA/"):
        seen.append(name)
seen += ["IntersectionPoints.cpp", "TryCatchSignal.cpp", "Triangulation.cpp"]
print("\n".join(seen))
