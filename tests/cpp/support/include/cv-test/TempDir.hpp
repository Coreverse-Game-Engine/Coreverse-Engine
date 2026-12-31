#ifndef COREVERSE_SUPPORT_CV_TEST_TEMPDIR_HPP
#define COREVERSE_SUPPORT_CV_TEST_TEMPDIR_HPP

#include <atomic>
#include <chrono>
#include <filesystem>
#include <string>
#include <system_error>

namespace cv_test {

/// A new, empty directory under the system temporary directory, removed (with its contents) on destruction.
/// Unique across test processes, so `ctest -j` can run the same fixture in several of them.
class TempDir
{
public:
    TempDir()
    {
        static std::atomic<unsigned> counter{0};
        const auto base = std::filesystem::temp_directory_path();
        // create_directory() returns false for an existing directory: try the next name then.
        bool created = false;
        while (!created) {
            const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
            m_path = base / ("cv-test-" + std::to_string(stamp) + "-" + std::to_string(counter++));
            created = std::filesystem::create_directory(m_path);
        }
    }

    // only allocation failure can throw here; terminating is acceptable
    // NOLINTNEXTLINE(bugprone-exception-escape)
    ~TempDir()
    {
        std::error_code ignored;
        std::filesystem::remove_all(m_path, ignored);
    }

    TempDir(const TempDir&) = delete;
    TempDir& operator=(const TempDir&) = delete;
    TempDir(TempDir&&) = delete;
    TempDir& operator=(TempDir&&) = delete;

    [[nodiscard]] const std::filesystem::path& path() const noexcept
    {
        return m_path;
    }

private:
    std::filesystem::path m_path;
};

} // namespace cv_test

#endif // COREVERSE_SUPPORT_CV_TEST_TEMPDIR_HPP
