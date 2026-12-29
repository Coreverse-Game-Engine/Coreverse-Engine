#ifndef COREVERSE_RENDERER_RENDERER_SAMPLER_HPP
#define COREVERSE_RENDERER_RENDERER_SAMPLER_HPP

namespace renderer {

class RenderDevice;

enum class FilterMode {
    Nearest,
    Linear,
};

/// How a lookup between two mip levels is blended.
enum class MipmapMode {
    Nearest, ///< The nearest mip level only.
    Linear,  ///< Blend the two nearest levels (trilinear together with Linear filters).
};

enum class AddressMode {
    Repeat,
    MirroredRepeat,
    ClampToEdge,
};

struct SamplerDesc {
    FilterMode minFilter = FilterMode::Linear;
    FilterMode magFilter = FilterMode::Linear;
    MipmapMode mipmapMode = MipmapMode::Linear;
    AddressMode addressModeU = AddressMode::Repeat;
    AddressMode addressModeV = AddressMode::Repeat;
    /// Anisotropic filtering: values <= 1 turn it off; larger values are clamped to what the
    /// device supports (and to 1 when the device does not offer the feature at all).
    float maxAnisotropy = 1.0F;
    float minLod = 0.0F;
    float maxLod = 1000.0F; ///< Effectively "all levels"; clamped by the image's own level count.
};

/// Move-only RAII handle to a sampler state object. Created by RenderDevice::CreateSampler();
/// same ownership rule as every device-owned resource: destroy it before the device's Shutdown().
class Sampler
{
public:
    Sampler() noexcept = default;
    ~Sampler();

    Sampler(const Sampler&) = delete;
    Sampler& operator=(const Sampler&) = delete;

    Sampler(Sampler&& other) noexcept;
    Sampler& operator=(Sampler&& other) noexcept;

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_nativeHandle != nullptr;
    }

    /// Backend-owned opaque resource pointer; same contract as Buffer::GetNativeHandle().
    [[nodiscard]] void* GetNativeHandle() const noexcept
    {
        return m_nativeHandle;
    }

private:
    friend class RenderDevice;

    Sampler(RenderDevice* device, void* nativeHandle) noexcept : m_device(device), m_nativeHandle(nativeHandle) {}

    void Release() noexcept;

    RenderDevice* m_device = nullptr;
    void* m_nativeHandle = nullptr;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_SAMPLER_HPP
