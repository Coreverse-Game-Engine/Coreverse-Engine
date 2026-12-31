#ifndef COREVERSE_RENDERER_RENDERER_GRAPHICSPIPELINE_HPP
#define COREVERSE_RENDERER_RENDERER_GRAPHICSPIPELINE_HPP

#include <cstdint>
#include <span>
#include <string_view>

namespace renderer {

class ParameterLayout;
class RenderDevice;
class ShaderModule;

/// Vertex attribute formats the renderer needs so far (32-bit float vectors).
enum class VertexFormat {
    Float2,
    Float3,
    Float4,
};

/// One vertex attribute read from the (single) vertex buffer binding.
struct VertexAttribute {
    std::uint32_t location = 0; ///< `layout(location = N)` in the vertex shader.
    VertexFormat format = VertexFormat::Float3;
    std::uint32_t offset = 0; ///< Byte offset inside one vertex.
};

enum class CullMode {
    Off,  ///< No culling. (Not named `None`: X11 defines that as a macro.)
    Back, ///< Discard back faces. Front faces are counter-clockwise (as seen in a Y-up, GL-style clip space).
    Front,
};

/// One programmable stage of a pipeline: an entry point of a ShaderModule. Both stages of a
/// pipeline may name the same module (one SPIR-V file holding a vertex and a fragment entry point).
struct ShaderStageDesc {
    const ShaderModule* module = nullptr; ///< Must be valid and created by the same device; not kept after the call.
    std::string_view entryPoint = "main"; ///< Entry point name inside the module (case-sensitive).
};

/// Everything needed to build a graphics pipeline for the swapchain it is created against.
/// The shaders come from ShaderModules (RenderDevice::CreateShaderModule() / ShaderLoader::Load();
/// BuiltinShaders.hpp has the engine's own, compiled from Slang).
struct GraphicsPipelineDesc {
    ShaderStageDesc vertex;
    ShaderStageDesc fragment;

    /// One vertex buffer binding (binding 0), per-vertex rate; `vertexStride` bytes per vertex.
    std::uint32_t vertexStride = 0;
    std::span<const VertexAttribute> vertexAttributes;

    /// Size in bytes of the push constant block shared by both stages (0 = none; max 128, the
    /// minimum every Vulkan device supports; must be a multiple of 4). Push constants are how
    /// per-draw data such as a model matrix reaches the shaders; everything that changes less
    /// often goes through ParameterBlocks (below).
    std::uint32_t pushConstantSize = 0;

    /// One layout per descriptor set the shaders use: element N is the layout of set N, i.e. of
    /// the Slang `ParameterBlock<T>` the reflection reports with `set == N`
    /// (ShaderReflection::blocks; ParameterLayout is made from its `layout`). Empty = the shaders
    /// use no descriptor sets (the colored mesh shader). The pointers must be non-null and valid
    /// during the call only: the pipeline keeps what it needs, so the layouts may be destroyed
    /// afterwards. CommandBuffer::BindParameterBlock() later checks a block against the layout
    /// it was built for.
    std::span<const ParameterLayout* const> parameterLayouts;

    CullMode cullMode = CullMode::Back;
    bool depthTest = false;  ///< Needs a swapchain created with SwapchainDesc::depthBuffer.
    bool depthWrite = false; ///< Only meaningful together with depthTest.
};

/// Move-only RAII handle to a compiled graphics pipeline - same ownership rules as Buffer:
/// created by RenderDevice::CreateGraphicsPipeline(), released by the destructor, must be
/// destroyed before the device's Shutdown(). It is built for the swapchain's color/depth
/// formats; if a swapchain is recreated with different formats the pipeline must be rebuilt
/// (a plain resize keeps the formats).
class GraphicsPipeline
{
public:
    GraphicsPipeline() noexcept = default;
    ~GraphicsPipeline();

    GraphicsPipeline(const GraphicsPipeline&) = delete;
    GraphicsPipeline& operator=(const GraphicsPipeline&) = delete;

    GraphicsPipeline(GraphicsPipeline&& other) noexcept;
    GraphicsPipeline& operator=(GraphicsPipeline&& other) noexcept;

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_nativeHandle != nullptr;
    }

    [[nodiscard]] std::uint32_t GetPushConstantSize() const noexcept
    {
        return m_pushConstantSize;
    }

    /// Backend-specific handle (a heap-allocated struct in the Vulkan backend); same contract
    /// as Buffer::GetNativeHandle().
    [[nodiscard]] void* GetNativeHandle() const noexcept
    {
        return m_nativeHandle;
    }

private:
    friend class RenderDevice;

    GraphicsPipeline(RenderDevice* device, void* nativeHandle, std::uint32_t pushConstantSize) noexcept
        : m_device(device), m_nativeHandle(nativeHandle), m_pushConstantSize(pushConstantSize)
    {}

    void Release() noexcept;

    RenderDevice* m_device = nullptr;
    void* m_nativeHandle = nullptr;
    std::uint32_t m_pushConstantSize = 0;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_GRAPHICSPIPELINE_HPP
