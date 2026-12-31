#ifndef COREVERSE_RENDERER_RENDERER_PARAMETERLAYOUT_HPP
#define COREVERSE_RENDERER_RENDERER_PARAMETERLAYOUT_HPP

#include <cstdint>
#include <string>
#include <utility>
#include <vector>

namespace renderer {

class RenderDevice;

/// The kinds of resource a shader can bind through a ParameterBlock. Only what the renderer
/// supports today; Slang reflection that describes anything else is rejected by
/// ParseShaderReflection() instead of being half understood.
enum class DescriptorType {
    UniformBuffer, ///< A constant/uniform buffer (BufferUsage::UniformBuffer).
    SampledImage,  ///< A texture read through a separate sampler (ImageUsage::Sampled).
    Sampler,       ///< A sampler state object.
};

/// The shader stages a binding is visible to (a bitmask; the renderer has only graphics stages so far).
enum class ShaderStages : std::uint32_t {
    Vertex = 1U << 0,
    Fragment = 1U << 1,
};

constexpr ShaderStages operator|(ShaderStages lhs, ShaderStages rhs) noexcept
{
    return static_cast<ShaderStages>(static_cast<std::uint32_t>(lhs) | static_cast<std::uint32_t>(rhs));
}

constexpr bool HasFlag(ShaderStages value, ShaderStages flag) noexcept
{
    return (static_cast<std::uint32_t>(value) & static_cast<std::uint32_t>(flag)) != 0;
}

/// One resource slot inside a descriptor set.
struct DescriptorBindingDesc {
    std::uint32_t binding = 0; ///< `[[vk::binding(N, set)]]` / the register Slang assigned.
    DescriptorType type = DescriptorType::UniformBuffer;
    ShaderStages stages = ShaderStages::Vertex | ShaderStages::Fragment;

    /// Name of the shader parameter, for diagnostics only; it does not take part in comparisons.
    std::string name;

    /// Number of descriptors in the binding: 1 for a plain resource, N for a fixed array
    /// (`SamplerState samplers[16]`). 0 appears only in what ParseShaderReflection() returns and
    /// means an *unsized* array (`Texture2D textures[]`) whose length the shader leaves open; such a
    /// description cannot create a ParameterLayout until the length is filled in (BindlessTable does
    /// that). Arrays of more than one descriptor need the bindless path for any real size: sets from
    /// ordinary ParameterBlock pools hold at most a few hundred descriptors per type.
    std::uint32_t count = 1;
};

/// True if the two bindings are interchangeable for pipeline compatibility (everything but the name).
[[nodiscard]] constexpr bool SameBinding(const DescriptorBindingDesc& lhs, const DescriptorBindingDesc& rhs) noexcept
{
    return lhs.binding == rhs.binding && lhs.type == rhs.type && lhs.stages == rhs.stages && lhs.count == rhs.count;
}

/// The shape of one descriptor set - what one Slang `ParameterBlock<T>` turns into. Backend-agnostic
/// data: ParseShaderReflection() produces it from Slang's reflection JSON, RenderDevice::
/// CreateParameterLayout() turns it into the backend's own layout object.
struct ParameterLayoutDesc {
    std::vector<DescriptorBindingDesc> bindings;

    /// Create the set "update after bind": its descriptors may be rewritten while command buffers that
    /// use the set are still executing, as long as the GPU does not access the element being
    /// written, and elements nobody wrote may stay unwritten if no shader reads them (every binding
    /// becomes partially bound). This is what a bindless table needs. Requires
    /// RenderDevice::GetBindlessCapabilities().supported; creating the layout reports Unsupported
    /// otherwise. Blocks of such a layout are never taken from per-frame pools.
    bool updateAfterBind = false;

    /// The binding numbered `binding`, or nullptr.
    [[nodiscard]] const DescriptorBindingDesc* Find(std::uint32_t binding) const noexcept;

    /// True if a ParameterBlock built from `other` can be bound where this layout is expected:
    /// same bindings with the same types, stages and descriptor counts and the same updateAfterBind
    /// setting; names ignored, order ignored.
    [[nodiscard]] bool IsCompatibleWith(const ParameterLayoutDesc& other) const noexcept;
};

/// Move-only RAII handle to a descriptor set layout, created by RenderDevice::CreateParameterLayout().
/// It is what GraphicsPipelineDesc::parameterLayouts takes and what a ParameterBlock is allocated
/// against. Destroy it before the device's Shutdown(), like every device-owned resource; it may be
/// destroyed while pipelines and blocks created from it still exist (they keep what they need).
class ParameterLayout
{
public:
    ParameterLayout() noexcept = default;
    ~ParameterLayout();

    ParameterLayout(const ParameterLayout&) = delete;
    ParameterLayout& operator=(const ParameterLayout&) = delete;

    ParameterLayout(ParameterLayout&& other) noexcept;
    ParameterLayout& operator=(ParameterLayout&& other) noexcept;

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_nativeHandle != nullptr;
    }

    /// The description this layout was created from.
    [[nodiscard]] const ParameterLayoutDesc& GetDesc() const noexcept
    {
        return m_desc;
    }

    /// Backend-owned opaque handle; same contract as Buffer::GetNativeHandle().
    [[nodiscard]] void* GetNativeHandle() const noexcept
    {
        return m_nativeHandle;
    }

private:
    friend class RenderDevice;

    ParameterLayout(RenderDevice* device, void* nativeHandle, ParameterLayoutDesc desc) noexcept
        : m_device(device), m_nativeHandle(nativeHandle), m_desc(std::move(desc))
    {}

    void Release() noexcept;

    RenderDevice* m_device = nullptr;
    void* m_nativeHandle = nullptr;
    ParameterLayoutDesc m_desc;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_PARAMETERLAYOUT_HPP
