// Logging never feeds back into the mesh code.
#pragma once
#include <ostream>
struct OracleLog { template<class T> const OracleLog &operator<<(const T &) const { return *this; } };
#define BOOST_LOG_TRIVIAL(level) OracleLog{}
