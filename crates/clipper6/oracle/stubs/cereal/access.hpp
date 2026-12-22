#pragma once
// Just enough of cereal for headers whose serialization is never instantiated here.
namespace cereal {
class access;
template<class T> struct construct { template<class... A> void operator()(A&&...); T* ptr(); };
enum class specialization { member_load_save, member_serialize, non_member_load_save };
template<class Archive, class T, specialization S> struct specialize {};
}
