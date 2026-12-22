// Every stub ends here: a call means the oracle left the code it can vouch for.
#pragma once
#include <cstdio>
#include <cstdlib>
[[noreturn]] inline void oracle_stub_called(const char *what)
{
    std::fprintf(stderr, "ORACLE STUB CALLED: %s\n", what);
    std::fflush(stderr);
    std::abort();
}
#define ORACLE_STUB() oracle_stub_called(__PRETTY_FUNCTION__)
