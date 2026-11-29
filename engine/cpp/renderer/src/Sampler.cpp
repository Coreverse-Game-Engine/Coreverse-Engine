#include "renderer/Sampler.hpp"

#include "renderer/RenderDevice.hpp"

namespace renderer {

Sampler::~Sampler()
{
    Release();
}

Sampler::Sampler(Sampler&& other) noexcept : m_device(other.m_device), m_nativeHandle(other.m_nativeHandle)
{
    other.m_device = nullptr;
    other.m_nativeHandle = nullptr;
}

Sampler& Sampler::operator=(Sampler&& other) noexcept
{
    if (this != &other) {
        Release();
        m_device = other.m_device;
        m_nativeHandle = other.m_nativeHandle;
        other.m_device = nullptr;
        other.m_nativeHandle = nullptr;
    }
    return *this;
}

void Sampler::Release() noexcept
{
    if (m_nativeHandle != nullptr && m_device != nullptr) {
        m_device->ReleaseSampler(m_nativeHandle);
    }
    m_nativeHandle = nullptr;
    m_device = nullptr;
}

} // namespace renderer
