// SPDX-License-Identifier: AGPL-3.0-only
// Silences Studio's log, which nothing here reads back.
#include "libslic3r/Log.hpp"

namespace Slic3r::log_detail {
bool log_enabled(LogLevel) { return false; }
void write_failed(std::ostream &) noexcept {}
LogStream::LogStream(LogLevel level, const char *, int, const char *) : m_level(level) {}
LogStream::~LogStream() {}
}
