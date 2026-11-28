// Renderer M3 proof: RenderDevice::UploadBuffer() / CopyBuffer() and Buffer::Read() -- how data
// gets into a GpuOnly buffer (through the device's staging buffer) and back out of it:
//
//   * upload -> GPU-side copy into a GpuToCpu buffer -> Read() returns exactly what was uploaded;
//   * offsets (neighbouring bytes stay untouched), many small uploads, an upload larger than the
//     staging buffer's maximum (chunked), the staging buffer growing between calls;
//   * a host-visible destination (CpuToGpu) works too and reads back directly;
//   * every misuse is an error and not a validation-layer message or a crash: missing
//     TransferSrc/TransferDst, range outside the buffer, null data, overlapping copy inside one
//     buffer, an empty Buffer, a Buffer of another device; Read() on a GpuOnly buffer is
//     Unsupported;
//   * a (simulated) lost device is reported as DeviceLost.
//
// Run with the validation layer (CV_REQUIRE_VALIDATION=1 makes a missing layer a failure): a
// missing or wrong barrier shows up there.

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "renderer/Diagnostics.hpp"
#include "renderer/RenderDeviceFactory.hpp"

namespace {

using renderer::Buffer;
using renderer::BufferDesc;
using renderer::BufferMemoryUsage;
using renderer::BufferUsage;

/// True when the environment variable is set to something other than "" / "0". std::getenv is
/// flagged as unsafe by MSVC (C4996), hence the _dupenv_s.
bool EnvFlagSet(const char* name)
{
#if defined(_WIN32)
    char* value = nullptr;
    std::size_t length = 0;
    if (_dupenv_s(&value, &length, name) != 0 || value == nullptr) {
        return false;
    }
    const bool set = value[0] != '\0' && value[0] != '0';
    std::free(value);
    return set;
#else
    const char* value = std::getenv(name);
    return value != nullptr && value[0] != '\0' && value[0] != '0';
#endif
}

bool Fail(const std::string& what)
{
    std::fprintf(stderr, "FAIL: %s\n", what.c_str());
    return false;
}

bool Fail(const std::string& what, const renderer::RenderError& error)
{
    return Fail(what + ": " + error.detail);
}

/// Deterministic pseudo-random bytes (xorshift), different for every `seed`.
std::vector<std::byte> Pattern(std::size_t size, std::uint32_t seed)
{
    std::vector<std::byte> bytes(size);
    std::uint32_t state = seed * 2654435761u + 12345u;
    for (std::byte& b : bytes) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        b = static_cast<std::byte>(state & 0xFFu);
    }
    return bytes;
}

std::expected<Buffer, renderer::RenderError>
MakeBuffer(renderer::RenderDevice& device, std::size_t size, BufferUsage usage, BufferMemoryUsage memory)
{
    BufferDesc desc{};
    desc.size = size;
    desc.usage = usage;
    desc.memoryUsage = memory;
    return device.CreateBuffer(desc);
}

constexpr BufferUsage kUploadable = BufferUsage::VertexBuffer | BufferUsage::TransferSrc | BufferUsage::TransferDst;

/// Copies [offset, offset + size) of the GPU buffer into a GpuToCpu buffer and reads it.
bool ReadBack(
    renderer::RenderDevice& device,
    const Buffer& source,
    std::size_t offset,
    std::size_t size,
    std::vector<std::byte>& out
)
{
    auto staging = MakeBuffer(device, size, BufferUsage::TransferDst, BufferMemoryUsage::GpuToCpu);
    if (!staging) {
        return Fail("CreateBuffer (readback)", staging.error());
    }
    if (auto copied = device.CopyBuffer(source, *staging, size, offset, 0); !copied) {
        return Fail("CopyBuffer (readback)", copied.error());
    }
    out.assign(size, std::byte{0});
    if (auto read = staging->Read(out.data(), size); !read) {
        return Fail("Buffer::Read (readback)", read.error());
    }
    return true;
}

bool Equal(const std::vector<std::byte>& a, const std::byte* b, std::size_t size)
{
    return a.size() == size && std::memcmp(a.data(), b, size) == 0;
}

bool TestRoundTrips(renderer::RenderDevice& device)
{
    // --- basic: the whole buffer ---
    {
        auto gpu = MakeBuffer(device, 1000, kUploadable, BufferMemoryUsage::GpuOnly);
        if (!gpu) {
            return Fail("CreateBuffer (GpuOnly)", gpu.error());
        }
        const auto data = Pattern(1000, 1);
        if (auto up = device.UploadBuffer(*gpu, data.data(), data.size()); !up) {
            return Fail("UploadBuffer (whole buffer)", up.error());
        }
        std::vector<std::byte> back;
        if (!ReadBack(device, *gpu, 0, 1000, back) || !Equal(back, data.data(), 1000)) {
            return Fail("whole-buffer round trip returned different bytes");
        }
    }

    // --- offsets: neighbours stay untouched ---
    {
        auto gpu = MakeBuffer(device, 1000, kUploadable, BufferMemoryUsage::GpuOnly);
        if (!gpu) {
            return Fail("CreateBuffer (GpuOnly, offsets)", gpu.error());
        }
        const std::vector<std::byte> zeros(1000, std::byte{0});
        const auto patch = Pattern(100, 2);
        if (!device.UploadBuffer(*gpu, zeros.data(), zeros.size()) ||
            !device.UploadBuffer(*gpu, patch.data(), patch.size(), 333)) {
            return Fail("UploadBuffer (offset) failed");
        }
        std::vector<std::byte> back;
        if (!ReadBack(device, *gpu, 0, 1000, back)) {
            return false;
        }
        std::vector<std::byte> expected = zeros;
        std::memcpy(expected.data() + 333, patch.data(), patch.size());
        if (!Equal(back, expected.data(), expected.size())) {
            return Fail("an upload at an offset touched bytes outside its range, or missed its range");
        }
        // Partial readback from an offset.
        std::vector<std::byte> middle;
        if (!ReadBack(device, *gpu, 330, 110, middle) || !Equal(middle, expected.data() + 330, 110)) {
            return Fail("CopyBuffer with a source offset returned the wrong range");
        }
    }

    // --- many small uploads reusing the staging buffer ---
    {
        constexpr std::size_t kTotal = 12000;
        constexpr std::size_t kPiece = 37;
        auto gpu = MakeBuffer(device, kTotal, kUploadable, BufferMemoryUsage::GpuOnly);
        if (!gpu) {
            return Fail("CreateBuffer (GpuOnly, small uploads)", gpu.error());
        }
        const auto data = Pattern(kTotal, 3);
        for (std::size_t at = 0; at < kTotal; at += kPiece) {
            const std::size_t n = std::min(kPiece, kTotal - at);
            if (auto up = device.UploadBuffer(*gpu, data.data() + at, n, at); !up) {
                return Fail("UploadBuffer (small piece at " + std::to_string(at) + ")", up.error());
            }
        }
        std::vector<std::byte> back;
        if (!ReadBack(device, *gpu, 0, kTotal, back) || !Equal(back, data.data(), kTotal)) {
            return Fail("many small uploads did not add up to the data");
        }
    }

    // --- staging buffer growth: small, then bigger than its minimum, then small again ---
    {
        constexpr std::size_t kBig = 3 * 1024 * 1024 + 17;
        auto gpu = MakeBuffer(device, kBig + 64, kUploadable, BufferMemoryUsage::GpuOnly);
        if (!gpu) {
            return Fail("CreateBuffer (GpuOnly, growth)", gpu.error());
        }
        const auto small1 = Pattern(16, 4);
        const auto big = Pattern(kBig, 5);
        const auto small2 = Pattern(16, 6);
        if (!device.UploadBuffer(*gpu, small1.data(), small1.size(), 0) ||
            !device.UploadBuffer(*gpu, big.data(), big.size(), 32) ||
            !device.UploadBuffer(*gpu, small2.data(), small2.size(), kBig + 48)) {
            return Fail("UploadBuffer (growth sequence) failed");
        }
        std::vector<std::byte> back;
        if (!ReadBack(device, *gpu, 0, kBig + 64, back) ||
            !Equal({back.begin(), back.begin() + 16}, small1.data(), 16) ||
            !Equal({back.begin() + 32, back.begin() + 32 + kBig}, big.data(), kBig) ||
            !Equal({back.begin() + kBig + 48, back.end()}, small2.data(), 16)) {
            return Fail("data around a staging buffer growth is wrong");
        }
    }

    // --- larger than the staging maximum: chunked transparently ---
    {
        constexpr std::size_t kHuge = 16 * 1024 * 1024 + 12345;
        auto gpu = MakeBuffer(device, kHuge, kUploadable, BufferMemoryUsage::GpuOnly);
        if (!gpu) {
            return Fail("CreateBuffer (GpuOnly, huge)", gpu.error());
        }
        const auto data = Pattern(kHuge, 7);
        if (auto up = device.UploadBuffer(*gpu, data.data(), data.size()); !up) {
            return Fail("UploadBuffer (huge)", up.error());
        }
        std::vector<std::byte> back;
        if (!ReadBack(device, *gpu, 0, kHuge, back) || !Equal(back, data.data(), kHuge)) {
            return Fail("a chunked upload returned different bytes");
        }
    }

    // --- a host-visible destination: UploadBuffer works, Read() sees the data directly ---
    {
        auto cpu = MakeBuffer(device, 512, BufferUsage::TransferDst, BufferMemoryUsage::CpuToGpu);
        if (!cpu) {
            return Fail("CreateBuffer (CpuToGpu)", cpu.error());
        }
        const auto data = Pattern(512, 8);
        if (auto up = device.UploadBuffer(*cpu, data.data(), data.size()); !up) {
            return Fail("UploadBuffer (CpuToGpu destination)", up.error());
        }
        std::vector<std::byte> back(512);
        if (auto read = cpu->Read(back.data(), back.size()); !read || !Equal(back, data.data(), 512)) {
            return Fail("Read() of a CpuToGpu buffer after UploadBuffer returned different bytes");
        }
    }

    // --- GPU-to-GPU copy, also inside one buffer (non-overlapping ranges) ---
    {
        auto gpu = MakeBuffer(device, 256, kUploadable, BufferMemoryUsage::GpuOnly);
        if (!gpu) {
            return Fail("CreateBuffer (GpuOnly, copy)", gpu.error());
        }
        const auto data = Pattern(256, 9);
        if (!device.UploadBuffer(*gpu, data.data(), 128, 0)) {
            return Fail("UploadBuffer (copy source) failed");
        }
        if (auto copied = device.CopyBuffer(*gpu, *gpu, 64, 16, 160); !copied) {
            return Fail("CopyBuffer inside one buffer (disjoint ranges)", copied.error());
        }
        std::vector<std::byte> back;
        if (!ReadBack(device, *gpu, 160, 64, back) || !Equal(back, data.data() + 16, 64)) {
            return Fail("CopyBuffer inside one buffer copied the wrong bytes");
        }
    }
    return true;
}

bool TestMisuse(renderer::RenderDevice& device)
{
    auto gpu = MakeBuffer(device, 64, kUploadable, BufferMemoryUsage::GpuOnly);
    auto noTransfer = MakeBuffer(device, 64, BufferUsage::VertexBuffer, BufferMemoryUsage::CpuToGpu);
    auto dstOnly = MakeBuffer(device, 64, BufferUsage::TransferDst, BufferMemoryUsage::GpuToCpu);
    if (!gpu || !noTransfer || !dstOnly) {
        return Fail("CreateBuffer for the misuse tests failed");
    }
    const auto data = Pattern(64, 10);

    const auto expectError = [](const auto& result, const char* what, const char* detailContains) {
        if (result) {
            return Fail(std::string(what) + " unexpectedly succeeded");
        }
        if (detailContains != nullptr && result.error().detail.find(detailContains) == std::string::npos) {
            return Fail(
                std::string(what) + ": error '" + result.error().detail + "' does not mention '" + detailContains + "'"
            );
        }
        return true;
    };

    if (!expectError(
            device.UploadBuffer(*noTransfer, data.data(), 16), "UploadBuffer without TransferDst", "TransferDst"
        ) ||
        !expectError(device.UploadBuffer(*gpu, data.data(), 65), "UploadBuffer past the end", "out of bounds") ||
        !expectError(
            device.UploadBuffer(*gpu, data.data(), 16, 60),
            "UploadBuffer with offset+size past the end",
            "out of bounds"
        ) ||
        !expectError(
            device.UploadBuffer(*gpu, data.data(), 1, 65), "UploadBuffer with the offset past the end", "out of bounds"
        ) ||
        !expectError(device.UploadBuffer(*gpu, nullptr, 16), "UploadBuffer with null data", nullptr) ||
        !expectError(
            device.UploadBuffer(Buffer{}, data.data(), 16), "UploadBuffer to an empty Buffer", "valid Buffer"
        )) {
        return false;
    }
    if (!device.UploadBuffer(*gpu, data.data(), 0)) {
        return Fail("a zero-size UploadBuffer should be a no-op");
    }

    if (!expectError(device.CopyBuffer(*dstOnly, *dstOnly, 8), "CopyBuffer without TransferSrc", "TransferSrc") ||
        !expectError(device.CopyBuffer(*gpu, *noTransfer, 8), "CopyBuffer without TransferDst", "TransferDst") ||
        !expectError(device.CopyBuffer(*gpu, *dstOnly, 65), "CopyBuffer past the end", "out of bounds") ||
        !expectError(
            device.CopyBuffer(*gpu, *dstOnly, 8, 60, 0),
            "CopyBuffer with the source range past the end",
            "out of bounds"
        ) ||
        !expectError(
            device.CopyBuffer(*gpu, *gpu, 32, 0, 16), "CopyBuffer with overlapping ranges in one buffer", "overlap"
        ) ||
        !expectError(device.CopyBuffer(Buffer{}, *gpu, 8), "CopyBuffer from an empty Buffer", "valid Buffer")) {
        return false;
    }
    if (!device.CopyBuffer(*gpu, *dstOnly, 0)) {
        return Fail("a zero-size CopyBuffer should be a no-op");
    }

    // Read(): GpuOnly is Unsupported, bounds and nulls are errors.
    std::vector<std::byte> sink(64);
    const auto onGpuOnly = gpu->Read(sink.data(), 16);
    if (onGpuOnly || onGpuOnly.error().code != renderer::RenderErrorCode::Unsupported) {
        return Fail("Read() of a GpuOnly buffer should be Unsupported");
    }
    if (!expectError(dstOnly->Read(sink.data(), 65), "Read past the end", "out of bounds") ||
        !expectError(dstOnly->Read(nullptr, 8), "Read into null", nullptr) ||
        !expectError(Buffer{}.Read(sink.data(), 8), "Read of an empty Buffer", "invalid")) {
        return false;
    }
    if (!dstOnly->Read(sink.data(), 0)) {
        return Fail("a zero-size Read should be a no-op");
    }

    // A buffer of another device is refused before its handle is touched.
    auto otherDevice = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
    if (!otherDevice) {
        return Fail("could not create a second device", otherDevice.error());
    }
    {
        auto foreign = MakeBuffer(**otherDevice, 64, kUploadable, BufferMemoryUsage::GpuOnly);
        if (!foreign) {
            return Fail("CreateBuffer on the second device", foreign.error());
        }
        if (!expectError(
                device.UploadBuffer(*foreign, data.data(), 16), "UploadBuffer to another device's buffer", "this device"
            ) ||
            !expectError(
                device.CopyBuffer(*foreign, *gpu, 8), "CopyBuffer from another device's buffer", "this device"
            )) {
            return false;
        }
    }
    (*otherDevice)->Shutdown();
    return true;
}

bool TestDeviceLoss()
{
    auto deviceResult = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
    if (!deviceResult) {
        return Fail("CreateRenderDevice (device loss test)", deviceResult.error());
    }
    std::unique_ptr<renderer::RenderDevice> device = std::move(*deviceResult);
    bool ok = false;
    {
        auto a = MakeBuffer(*device, 64, kUploadable, BufferMemoryUsage::GpuOnly);
        auto b = MakeBuffer(*device, 64, kUploadable, BufferMemoryUsage::GpuOnly);
        if (a && b) {
            const auto data = Pattern(64, 11);
            const bool worksBefore = device->UploadBuffer(*a, data.data(), data.size()).has_value();
            device->SimulateDeviceLossForTesting();
            const auto upload = device->UploadBuffer(*a, data.data(), data.size());
            const auto copy = device->CopyBuffer(*a, *b, 8);
            ok = worksBefore && !upload && upload.error().code == renderer::RenderErrorCode::DeviceLost && !copy &&
                 copy.error().code == renderer::RenderErrorCode::DeviceLost;
            if (!ok) {
                Fail("after a simulated device loss UploadBuffer/CopyBuffer must report DeviceLost");
            }
        } else {
            Fail("CreateBuffer (device loss test)");
        }
    }
    device->Shutdown();
    return ok;
}

} // namespace

int main()
{
    auto deviceResult = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
    if (!deviceResult) {
        std::fprintf(stderr, "CreateRenderDevice failed: %s\n", deviceResult.error().detail.c_str());
        return 1;
    }
    std::unique_ptr<renderer::RenderDevice> device = std::move(*deviceResult);

    std::printf(
        "device: %.*s, validation %s\n",
        static_cast<int>(device->GetDeviceName().size()),
        device->GetDeviceName().data(),
        device->IsValidationEnabled() ? "ON" : "off"
    );
    if (EnvFlagSet("CV_REQUIRE_VALIDATION") && !device->IsValidationEnabled()) {
        std::fprintf(stderr, "CV_REQUIRE_VALIDATION is set but the validation layer is not running\n");
        device->Shutdown();
        return 1;
    }

    bool ok = TestRoundTrips(*device) && TestMisuse(*device);
    device->Shutdown();
    ok = ok && TestDeviceLoss();

    if (renderer::ValidationErrorCount() != 0) {
        std::fprintf(
            stderr,
            "FAIL: the validation layer reported %zu error(s)\n",
            static_cast<std::size_t>(renderer::ValidationErrorCount())
        );
        ok = false;
    }
    if (!ok) {
        return 1;
    }
    std::printf("buffer upload OK\n");
    return 0;
}
