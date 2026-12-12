#include <cstdint>
#include <string>

extern "C" int aegis64_probe_main() {
    std::string value = "aegis64";
    value += "-cxx";
    return static_cast<int>(value.size()) + static_cast<int>(sizeof(std::uint64_t));
}
