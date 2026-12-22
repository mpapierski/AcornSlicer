// ColorSpaceConvert.cpp converts to and from wxColour for the GUI only.
#pragma once
#include <string>
#include "oracle_stub.hpp"
class wxColour
{
public:
    wxColour() = default;
    wxColour(unsigned char, unsigned char, unsigned char, unsigned char = 255) { ORACLE_STUB(); }
    unsigned char Red() const { ORACLE_STUB(); }
    unsigned char Green() const { ORACLE_STUB(); }
    unsigned char Blue() const { ORACLE_STUB(); }
    unsigned char Alpha() const { ORACLE_STUB(); }
};
