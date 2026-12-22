// Just enough of OpenCASCADE's types for Format/STEP.hpp to compile.
#pragma once
#include <memory>
#include <string>
#include "oracle_stub.hpp"
#define Handle(T) std::shared_ptr<T>
typedef bool Standard_Boolean;
class TopoDS_Shape {};
class TDocStd_Document {};
class XCAFDoc_ShapeTool {};
class XCAFDoc_DocumentTool {};
class XCAFApp_Application
{
public:
    static std::shared_ptr<XCAFApp_Application> GetApplication() { ORACLE_STUB(); }
};
class Message_ProgressScope {};
class Message_ProgressIndicator
{
public:
    virtual ~Message_ProgressIndicator() = default;
    virtual Standard_Boolean UserBreak() { return false; }
    virtual void Show(const Message_ProgressScope &, const Standard_Boolean) {}
    double GetPosition() const { return 0.; }
};
