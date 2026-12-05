#include <fmt/format.h>
#include <lz4.h>
#include <zlib.h>

#include <array>
#include <string_view>

int main() {
    constexpr std::string_view input = "Dorn comparative benchmark";
    std::array<char, 128> compressed{};
    std::array<char, 128> restored{};
    int packed = LZ4_compress_default(input.data(), compressed.data(), input.size(), compressed.size());
    if (packed <= 0) return 1;
    int unpacked = LZ4_decompress_safe(compressed.data(), restored.data(), packed, restored.size());
    if (unpacked < 0 || std::string_view(restored.data(), unpacked) != input) return 2;
    auto *bytes = reinterpret_cast<const Bytef *>(input.data());
    if (crc32(0, bytes, input.size()) == 0) return 3;
    return fmt::format("{}:{}", zlibVersion(), LZ4_versionString()) == "1.3.1:1.10.0" &&
           FMT_VERSION == 110002 ? 0 : 4;
}
