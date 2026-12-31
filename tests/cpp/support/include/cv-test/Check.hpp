#ifndef COREVERSE_SUPPORT_CV_TEST_CHECK_HPP
#define COREVERSE_SUPPORT_CV_TEST_CHECK_HPP

#include <gtest/gtest.h>
#include <source_location>
#include <string_view>

namespace cv_test {

/// A non-fatal GoogleTest failure at the caller's line, with `what` as the message, unless `ok`.
/// For checks that are better described by a sentence than by the compared expression.
inline void Check(bool ok, std::string_view what, std::source_location where = std::source_location::current())
{
    if (!ok) {
        ADD_FAILURE_AT(where.file_name(), static_cast<int>(where.line())) << what;
    }
}

} // namespace cv_test

#endif // COREVERSE_SUPPORT_CV_TEST_CHECK_HPP
