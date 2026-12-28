// The FFI calls that may be made from several threads at once. Run under ThreadSanitizer (the `tsan`
// validation phase, which sees the C++ side only: the Rust static library is not instrumented).

#include <cstddef>
#include <cstdint>
#include <fstream>
#include <gtest/gtest.h>
#include <string>
#include <thread>
#include <vector>

#include "cv-test/TempDir.hpp"
#include "ffi.h"

namespace {

constexpr int kThreads = 4;
constexpr int kIterations = 50;
constexpr std::uint8_t kRootConfig = 3;
constexpr std::uint8_t kModeDevelopment = 0;
constexpr std::uint8_t kSeverityError = 4;

/// Runs `work(thread index)` on kThreads threads and waits for all of them.
template <typename Work> void OnThreads(Work work)
{
    std::vector<std::thread> threads;
    threads.reserve(kThreads);
    for (int index = 0; index < kThreads; ++index) {
        threads.emplace_back(work, index);
    }
    for (std::thread& thread : threads) {
        thread.join();
    }
}

TEST(FfiConcurrency, DiagnosticsFromSeveralThreads)
{
    static const bool registered = ffi_producer_register("CV-CONCURRENCY-TEST", "Concurrency Test", "Coreverse");
    ASSERT_TRUE(registered);

    const cv_test::TempDir project;
    Logger* logger = ffi_logger_create();
    ASSERT_NE(logger, nullptr);
    ASSERT_TRUE(ffi_logger_add_file_sink(logger, project.path().string().c_str()));

    OnThreads([logger](int) {
        for (int i = 0; i < kIterations; ++i) {
            DiagnosticBuilder* builder = ffi_diagnostic_builder_create(
                "CV-CONCURRENCY-TEST", "TEST", 1, kSeverityError, "concurrent diagnostic"
            );
            ASSERT_NE(builder, nullptr);
            EXPECT_TRUE(ffi_diagnostic_builder_emit(logger, builder));
        }
    });

    // Read before shutdown, which deletes the log of a non-persistent sink.
    int lines = 0;
    std::ifstream log(project.path() / "Logs" / "latest.log");
    for (std::string line; std::getline(log, line);) {
        lines += line.find("concurrent diagnostic") != std::string::npos ? 1 : 0;
    }
    EXPECT_EQ(lines, kThreads * kIterations) << "diagnostics were lost or interleaved";

    ffi_logger_shutdown(logger);
    ffi_logger_destroy(logger);
}

TEST(FfiConcurrency, VfsFromSeveralThreads)
{
    // The VFS is process-wide and cannot be shut down: one directory for the life of the process.
    static const cv_test::TempDir project;
    static const bool initialized = ffi_vfs_init(project.path().string().c_str(), nullptr, kModeDevelopment);
    ASSERT_TRUE(initialized);

    OnThreads([](int index) {
        const std::string name = "thread-" + std::to_string(index) + ".bin";
        for (int i = 0; i < kIterations; ++i) {
            const std::string written = std::to_string(index) + ':' + std::to_string(i);
            ASSERT_TRUE(ffi_vfs_write_bytes(
                kRootConfig, name.c_str(), reinterpret_cast<const std::uint8_t*>(written.data()), written.size()
            ));
            std::uint8_t* data = nullptr;
            std::uintptr_t size = 0;
            ASSERT_TRUE(ffi_vfs_read_bytes(kRootConfig, name.c_str(), &data, &size));
            EXPECT_EQ(std::string(reinterpret_cast<const char*>(data), size), written);
            ffi_vfs_free_bytes(data, size);
        }
    });
}

} // namespace
