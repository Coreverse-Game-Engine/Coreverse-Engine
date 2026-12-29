#ifndef COREVERSE_SUPPORT_CV_TEST_VULKAN_HPP
#define COREVERSE_SUPPORT_CV_TEST_VULKAN_HPP

// Fixtures of the renderer tests. The binary has to link renderer::renderer.

#include <cstdint>
#include <cstdlib>
#include <gtest/gtest.h>
#include <memory>
#include <string_view>
#include <utility>

#include "renderer/Diagnostics.hpp"
#include "renderer/RenderDevice.hpp"
#include "renderer/RenderDeviceFactory.hpp"

namespace cv_test {

/// True if the environment variable is set to something other than "" or "0".
inline bool EnvFlag(const char* name)
{
#ifdef _MSC_VER
    #pragma warning(suppress : 4996) // getenv: read once, before any other thread of the test exists
#endif
    const char* value = std::getenv(name);
    return value != nullptr && *value != '\0' && std::string_view(value) != "0";
}

/// Fails the test if the validation layer reports an error while it runs. For tests that create their
/// own devices.
class ValidationTest : public testing::Test
{
protected:
    void SetUp() override
    {
        m_errorsBefore = renderer::ValidationErrorCount();
    }

    void TearDown() override
    {
        EXPECT_EQ(renderer::ValidationErrorCount(), m_errorsBefore)
            << "the validation layer reported errors (see the [vulkan] lines above)";
    }

private:
    std::uint64_t m_errorsBefore = 0;
};

/// A ValidationTest with a Vulkan device, shut down before the errors are counted.
/// With CV_REQUIRE_VALIDATION set, the test fails if the validation layer is not running.
class DeviceTest : public ValidationTest
{
protected:
    void SetUp() override
    {
        ValidationTest::SetUp();
        auto created = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
        ASSERT_TRUE(created) << "CreateRenderDevice failed: " << created.error().detail;
        m_device = std::move(*created);
        if (EnvFlag("CV_REQUIRE_VALIDATION")) {
            ASSERT_TRUE(m_device->IsValidationEnabled())
                << "CV_REQUIRE_VALIDATION is set but the validation layer is not running";
        }
    }

    void TearDown() override
    {
        if (m_device) {
            m_device->Shutdown();
            m_device.reset();
        }
        ValidationTest::TearDown();
    }

    [[nodiscard]] renderer::RenderDevice& Device() noexcept
    {
        return *m_device;
    }

private:
    std::unique_ptr<renderer::RenderDevice> m_device;
};

} // namespace cv_test

#endif // COREVERSE_SUPPORT_CV_TEST_VULKAN_HPP
