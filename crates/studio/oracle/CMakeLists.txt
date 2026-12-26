# Headless build of the pinned Bambu Studio slicer. See README.md.
cmake_minimum_required(VERSION 3.20)
set(CMAKE_OSX_SYSROOT /Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk CACHE PATH "")
set(CMAKE_OSX_DEPLOYMENT_TARGET 11.0 CACHE STRING "")
set(CMAKE_OSX_ARCHITECTURES arm64 CACHE STRING "")
project(studio_oracle LANGUAGES C CXX)
if(APPLE)
    enable_language(OBJCXX)
else()
    # As on arm64: libc++, whose sort decides ties, the same fused operations and no wider vectors in
    # Eigen, which would add in another order.
    add_compile_options(-stdlib=libc++ -mfma -U__AVX__ "SHELL:-include immintrin.h")
    add_link_options(-stdlib=libc++ -static-libstdc++ -fuse-ld=lld)
    # The programs share the precompiled header of the library.
    set(CMAKE_C_COMPILE_OPTIONS_PIE -fPIC)
    set(CMAKE_CXX_COMPILE_OPTIONS_PIE -fPIC)
endif()
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)
if(NOT CMAKE_BUILD_TYPE)
    set(CMAKE_BUILD_TYPE Release CACHE STRING "" FORCE)
endif()

set(SRC ${CMAKE_SOURCE_DIR}/src)
set(DEPS ${CMAKE_SOURCE_DIR}/deps/install)
set(CMAKE_PREFIX_PATH ${DEPS})

# --- The flags of the tag's CMakeLists.txt for an Apple Release build -------
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
string(APPEND CMAKE_C_FLAGS_RELEASE " -gline-tables-only")
string(APPEND CMAKE_CXX_FLAGS_RELEASE " -gline-tables-only")
add_compile_definitions(BOOST_NO_CXX98_FUNCTION_BASE _HAS_AUTO_PTR_ETC=0
    SLIC3R_GUI SLIC3R_DESKTOP_INTEGRATION BOOST_ASIO_DISABLE_KQUEUE
    wxUSE_UNICODE _UNICODE UNICODE)
add_compile_options(-fsigned-char -w -Werror=return-type)

include_directories(BEFORE ${CMAKE_SOURCE_DIR}/stubs/include)
include_directories(${SRC} ${SRC}/libigl ${SRC}/libslic3r ${SRC}/qhull/src ${SRC}/miniz
    ${SRC}/libnest2d/include ${SRC}/clipper2/Clipper2Lib/include ${SRC}/glu-libtess/include
    ${CMAKE_BINARY_DIR}/generated)
set(CHANGED ${SRC})
if(NOT APPLE)
    # Copies of Eigen and Clipper that compute like on arm64.
    set(CHANGED ${CMAKE_BINARY_DIR}/changed)
    file(COPY ${SRC}/eigen ${SRC}/clipper DESTINATION ${CHANGED})
    function(change file from to)
        file(READ ${CHANGED}/${file} before)
        string(REPLACE "${from}" "${to}" after "${before}")
        if(after STREQUAL before)
            message(FATAL_ERROR "${file} has no such lines")
        endif()
        file(WRITE ${CHANGED}/${file} "${after}")
    endfunction()
    # The order in which it adds the four floats of a vector.
    change(eigen/Eigen/src/Core/arch/SSE/PacketMath.h
        "Packet4f tmp = _mm_add_ps(a, _mm_movehl_ps(a,a));
  return pfirst<Packet4f>(_mm_add_ss(tmp, _mm_shuffle_ps(tmp,tmp, 1)));"
        "Packet4f tmp = _mm_hadd_ps(a, a);
  return pfirst<Packet4f>(_mm_hadd_ps(tmp, tmp));")
    # On arm64 it only fuses vectors, not the single numbers left over.
    change(eigen/Eigen/src/Core/arch/SSE/PacketMath.h
        "#ifdef __FMA__
template<> EIGEN_STRONG_INLINE float pmadd(const float& a,"
        "#if 0
template<> EIGEN_STRONG_INLINE float pmadd(const float& a,")
    # Numbers too large for an integer, as horizontal edges give. C++ leaves open what they become, and
    # arm64 takes the nearest one.
    change(clipper/clipper.cpp
        "return static_cast<cInt>((val < 0) ? (val - 0.5) : (val + 0.5));"
        "using Limits = std::numeric_limits<cInt>;
  val = (val < 0) ? (val - 0.5) : (val + 0.5);
  if (val >= double(Limits::max())) return Limits::max();
  if (val <= double(Limits::min())) return Limits::min();
  return val == val ? static_cast<cInt>(val) : 0;")
    include_directories(BEFORE ${CHANGED})
endif()
include_directories(BEFORE SYSTEM ${CHANGED}/eigen)
include_directories(SYSTEM ${DEPS}/include ${DEPS}/include/libnoise)

# SLIC3R_VERSION and the names of the app, as the pinned source has them.
include(../studio-src/repo/version.inc)
set(BBL_RELEASE_TO_PUBLIC 1)
set(BBL_INTERNAL_TESTING 0)
set(SLIC3R_BUILD_TIME "oracle")
set(SLIC3R_COMPILE_VERSION "")
configure_file(${SRC}/libslic3r/libslic3r_version.h.in generated/libslic3r_version.h @ONLY)
configure_file(${SRC}/libslic3r/BuildInfo.cpp.in generated/BuildInfo.cpp @ONLY)

find_package(TBB REQUIRED CONFIG PATHS ${DEPS} NO_DEFAULT_PATH)
set(Boost_USE_STATIC_LIBS ON)
find_package(Boost 1.84.0 EXACT REQUIRED CONFIG PATHS ${DEPS} NO_DEFAULT_PATH
    COMPONENTS filesystem thread log locale regex chrono atomic date_time iostreams)
find_package(PNG REQUIRED)
# Exact integers for CGAL and MD5 for the 3MF exporter; their versions cannot change a result.
if(APPLE)
    find_library(GMP_LIBRARY libgmp.a PATHS /opt/homebrew/opt/gmp/lib NO_DEFAULT_PATH REQUIRED)
    find_library(CRYPTO_LIBRARY libcrypto.a PATHS /opt/homebrew/opt/openssl@3/lib NO_DEFAULT_PATH REQUIRED)
    set(SYSTEM_LIBRARIES iconv "-framework Foundation" "-framework ModelIO" "-framework CoreFoundation"
        "-framework IOKit" "-framework AppKit")
else()
    find_library(GMP_LIBRARY libgmp.a REQUIRED)
    find_library(CRYPTO_LIBRARY libcrypto.a REQUIRED)
    set(SYSTEM_LIBRARIES pthread dl)
endif()

# --- Bundled libraries -------------------------------------------------------
file(GLOB admesh_src ${SRC}/admesh/*.cpp)
file(GLOB tess_src ${SRC}/glu-libtess/src/*.c)
file(GLOB qhull_src ${SRC}/qhull/src/libqhull_r/*.c ${SRC}/qhull/src/libqhullcpp/*.cpp)
file(GLOB shiny_src ${SRC}/Shiny/*.c)
file(GLOB clipper2_src ${SRC}/clipper2/Clipper2Lib/src/*.cpp)
# priorityq-heap.c is included by priorityq.c, usermem is replaced, tests excluded.
list(FILTER tess_src EXCLUDE REGEX "priorityq-heap\\.c$")
list(FILTER qhull_src EXCLUDE REGEX "(qt-qhull|usermem_r-cpp|_test)\\.")
if(NOT APPLE)
    # QhullQh.cpp replaces the function in it, which lld takes for an error.
    list(FILTER qhull_src EXCLUDE REGEX "userprintf_r\\.c$")
endif()
add_library(bundled STATIC ${admesh_src} ${tess_src} ${qhull_src} ${clipper2_src}
    ${CHANGED}/clipper/clipper_z.cpp ${SRC}/miniz/miniz.c ${SRC}/semver/semver.c
    ${SRC}/boost/nowide/iostream.cpp)
target_include_directories(bundled PRIVATE ${SRC}/glu-libtess ${SRC}/qhull/src)
target_link_libraries(bundled PUBLIC Boost::headers)

# --- libslic3r ---------------------------------------------------------------
file(STRINGS sources.txt slic3r_names)
if(NOT APPLE)
    list(FILTER slic3r_names EXCLUDE REGEX "\\.mm$")
endif()
list(TRANSFORM slic3r_names PREPEND ${SRC}/libslic3r/)
file(GLOB stub_src ${CMAKE_SOURCE_DIR}/stubs/*.cpp)
add_library(slic3r STATIC ${slic3r_names} ${stub_src}
    ${CMAKE_BINARY_DIR}/generated/BuildInfo.cpp
    ${SRC}/slic3r/Utils/ColorSpaceConvert.cpp
    ${SRC}/libnest2d/src/libnest2d.cpp
    ${CMAKE_SOURCE_DIR}/driver/dump.cpp
    ${CMAKE_SOURCE_DIR}/driver/schedule.cpp)
target_compile_definitions(slic3r PUBLIC USE_TBB TBB_USE_CAPTURED_EXCEPTION=0
    LIBNEST2D_THREADING_tbb LIBNEST2D_STATIC LIBNEST2D_OPTIMIZER_nlopt LIBNEST2D_GEOMETRIES_libslic3r)
target_include_directories(slic3r PUBLIC ${CMAKE_SOURCE_DIR}/driver)
target_precompile_headers(slic3r PRIVATE "$<$<COMPILE_LANGUAGE:CXX>:${SRC}/libslic3r/pchheader.hpp>")
set_source_files_properties(${SRC}/libslic3r/MacUtils.mm ${SRC}/libslic3r/Format/ModelIO.mm
    ${CMAKE_BINARY_DIR}/generated/BuildInfo.cpp PROPERTIES SKIP_PRECOMPILE_HEADERS ON)
# The tag turns the vectorizer off for these two (AppleClang 21 crash).
set_source_files_properties(${SRC}/libslic3r/PrintConfig.cpp ${SRC}/libslic3r/PresetBundle.cpp
    PROPERTIES COMPILE_OPTIONS -fno-vectorize)
target_link_libraries(slic3r PUBLIC bundled TBB::tbb TBB::tbbmalloc
    Boost::filesystem Boost::thread Boost::log Boost::locale Boost::regex Boost::chrono
    Boost::atomic Boost::date_time Boost::iostreams PNG::PNG
    ${DEPS}/lib/libnlopt.a ${DEPS}/lib/liblibnoise_static.a
    ${GMP_LIBRARY} ${CRYPTO_LIBRARY}
    expat z ${SYSTEM_LIBRARIES})

# The untouched sources only; its G-code is the reference for the dumping build.
add_executable(studio-pristine driver/oracle.cpp)
target_precompile_headers(studio-pristine REUSE_FROM slic3r)
target_link_libraries(studio-pristine PRIVATE slic3r)

# patched/ (the tag's files plus patches/oracle.patch) shadows the archive members.
file(GLOB_RECURSE patched_src ${CMAKE_SOURCE_DIR}/patched/*.cpp)
add_executable(studio-oracle driver/oracle.cpp ${patched_src})
target_precompile_headers(studio-oracle REUSE_FROM slic3r)
target_include_directories(studio-oracle PRIVATE ${SRC}/libslic3r/Fill ${SRC}/libslic3r/GCode)
target_link_libraries(studio-oracle PRIVATE slic3r)

# The kernel's fill takes the repeatable FillFloatingConcentric.cpp too.
add_executable(studio-kernel driver/kernel.cpp defined/Fill/FillFloatingConcentric.cpp)
target_precompile_headers(studio-kernel REUSE_FROM slic3r)
target_include_directories(studio-kernel PRIVATE ${SRC}/libslic3r/Fill)
target_link_libraries(studio-kernel PRIVATE slic3r)

# studio-oracle with Studio's two reads of freed memory replaced by what macOS leaves there, and a
# number too large for its type by what it becomes there (patches/defined.patch), for a reference that
# repeats exactly with --threads 1.
set(defined_src ${patched_src})
list(TRANSFORM defined_src REPLACE "/patched/(Fill/FillFloatingConcentric.cpp|GCode/SeamPlacer.cpp|TriangleMeshSlicer.cpp)$" "/defined/\\1")
add_executable(studio-defined driver/oracle.cpp ${defined_src})
target_precompile_headers(studio-defined REUSE_FROM slic3r)
target_include_directories(studio-defined PRIVATE ${SRC}/libslic3r/Fill ${SRC}/libslic3r/GCode)
target_link_libraries(studio-defined PRIVATE slic3r)
