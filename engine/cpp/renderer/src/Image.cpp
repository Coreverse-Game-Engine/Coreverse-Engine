#include "renderer/Image.hpp"

#include "renderer/RenderDevice.hpp"

namespace renderer {

Image::~Image()
{
    Release();
}

Image::Image(Image&& other) noexcept
    : m_device(other.m_device), m_nativeHandle(other.m_nativeHandle), m_desc(other.m_desc)
{
    other.m_device = nullptr;
    other.m_nativeHandle = nullptr;
    other.m_desc = {};
}

Image& Image::operator=(Image&& other) noexcept
{
    if (this != &other) {
        Release();
        m_device = other.m_device;
        m_nativeHandle = other.m_nativeHandle;
        m_desc = other.m_desc;
        other.m_device = nullptr;
        other.m_nativeHandle = nullptr;
        other.m_desc = {};
    }
    return *this;
}

void Image::Release() noexcept
{
    if (m_nativeHandle != nullptr && m_device != nullptr) {
        m_device->ReleaseImage(m_nativeHandle);
    }
    m_nativeHandle = nullptr;
    m_device = nullptr;
    m_desc = {};
}

} // namespace renderer
