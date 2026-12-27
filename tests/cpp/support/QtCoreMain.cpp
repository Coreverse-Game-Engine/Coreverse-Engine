// main() for GTest binaries whose tests need a Qt event loop but no window (signals, queued calls).
// Link cv_test::qt_core_main INSTEAD of GTest::gtest_main.

#include <QCoreApplication>
#include <gtest/gtest.h>

int main(int argc, char** argv)
{
    // GoogleTest first: it removes its own --gtest_* arguments before Qt sees the command line.
    testing::InitGoogleTest(&argc, argv);
    const QCoreApplication app(argc, argv);
    return RUN_ALL_TESTS();
}
