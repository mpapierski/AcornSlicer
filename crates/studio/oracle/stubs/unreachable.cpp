// SPDX-License-Identifier: AGPL-3.0-or-later
// Stand-ins for the files left out of the build. Each one aborts when called.
#include <boost/log/trivial.hpp>
#include "oracle_stub.hpp"
#include "libslic3r/Format/AssimpImport.hpp"
#include "libslic3r/Format/STEP.hpp"
#include "libslic3r/LogSink.hpp"
#include "libslic3r/MeshBoolean.hpp"
#include "libslic3r/SLA/IndexedMesh.hpp"
#include "nanosvg/nanosvg.h"

extern "C" {
NSVGimage *nsvgParse(char *, const char *, float) { ORACLE_STUB(); }
NSVGimage *nsvgParseFromFile(const char *, const char *, float) { ORACLE_STUB(); }
void nsvgDelete(NSVGimage *) { ORACLE_STUB(); }
}

namespace Slic3r {

// LogSink.cpp. Only the encrypted log file uses this sink; the console sink
// stays Boost's. The first function is asked by every log record and answers
// what Studio's does without such a sink.
bool LogSinkBackend::is_consuming_on_this_thread() { return false; }
LogSinkBackend::LogSinkBackend(const std::string &, const LogEncOptions &) { ORACLE_STUB(); }
bool LogSinkBackend::update_enc_option(const std::string &, const LogEncOptions &) { ORACLE_STUB(); }
void LogSinkBackend::consume(const boost::log::record_view &, const std::string &) { ORACLE_STUB(); }
std::string LogSinkUtil::get_log_filename_format(const std::string &, const LogEncOptions &) { ORACLE_STUB(); }

// Format/AssimpImport.cpp (assimp)
bool load_assimp_textured_model(const std::string &, TexturedMesh &, std::string *) { ORACLE_STUB(); }

// Format/STEP.cpp (OCCT)
Step::Step(std::string, ImportStepProgressFn, StepIsUtf8Fn) { ORACLE_STUB(); }
Step::~Step() { oracle_stub_called("Step::~Step()"); }
Step::Step_Status Step::load() { ORACLE_STUB(); }
Step::Step_Status Step::mesh(Model *, bool &, bool, double, double) { ORACLE_STUB(); }

// MeshBoolean.cpp (CGAL, mcut, OpenMeshCraft)
namespace MeshBoolean {
namespace cgal {
std::vector<TriangleMesh> segment(const TriangleMesh &, double, int) { ORACLE_STUB(); }
} // namespace cgal
namespace mcut {
void make_boolean(const TriangleMesh &, const TriangleMesh &, std::vector<TriangleMesh> &, const std::string &,
                  const BooleanCancelCB &, const BooleanProgressCB &, const BooleanFailedCB &) { ORACLE_STUB(); }
} // namespace mcut
} // namespace MeshBoolean

// SLA/IndexedMesh.cpp. FaceDetector.cpp is the only user.
namespace sla {
class IndexedMesh::AABBImpl
{};
IndexedMesh::IndexedMesh(const TriangleMesh &, bool) { ORACLE_STUB(); }
IndexedMesh::~IndexedMesh() { oracle_stub_called("IndexedMesh::~IndexedMesh()"); }
IndexedMesh::hit_result IndexedMesh::query_ray_hit(const Vec3d &, const Vec3d &) const { ORACLE_STUB(); }
} // namespace sla

} // namespace Slic3r
