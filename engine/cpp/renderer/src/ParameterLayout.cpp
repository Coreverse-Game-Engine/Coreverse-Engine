#include "renderer/ParameterLayout.hpp"

#include <algorithm>

#include "renderer/RenderDevice.hpp"

namespace renderer {

const DescriptorBindingDesc* ParameterLayoutDesc::Find(std::uint32_t binding) const noexcept
{
    if (const auto it = std::ranges::find_if(bindings, [&](const auto& entry) { return entry.binding == binding; });
        it != std::ranges::end(bindings)) {
        return &*it;
    }
    return nullptr;
}

bool ParameterLayoutDesc::IsCompatibleWith(const ParameterLayoutDesc& other) const noexcept
{
    if (updateAfterBind != other.updateAfterBind || bindings.size() != other.bindings.size()) {
        return false;
    }
    return std::ranges::all_of(bindings, [&other](const DescriptorBindingDesc& entry) {
        const DescriptorBindingDesc* match = other.Find(entry.binding);
        return match != nullptr && SameBinding(entry, *match);
    });
}
ParameterLayout::~ParameterLayout()
{
    Release();
}

ParameterLayout::ParameterLayout(ParameterLayout&& other) noexcept
    : m_device(other.m_device), m_nativeHandle(other.m_nativeHandle), m_desc(std::move(other.m_desc))
{
    other.m_device = nullptr;
    other.m_nativeHandle = nullptr;
    other.m_desc = {};
}

ParameterLayout& ParameterLayout::operator=(ParameterLayout&& other) noexcept
{
    if (this != &other) {
        Release();
        m_device = other.m_device;
        m_nativeHandle = other.m_nativeHandle;
        m_desc = std::move(other.m_desc);
        other.m_device = nullptr;
        other.m_nativeHandle = nullptr;
        other.m_desc = {};
    }
    return *this;
}

void ParameterLayout::Release() noexcept
{
    if (m_nativeHandle != nullptr && m_device != nullptr) {
        m_device->ReleaseParameterLayout(m_nativeHandle);
    }
    m_nativeHandle = nullptr;
    m_device = nullptr;
    m_desc = {};
}

} // namespace renderer
