#include "WelcomeSmokeTest.hpp"

#include <QCoreApplication>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QImage>
#include <QString>
#include <QStringList>
#include <QVariant>
#include <algorithm>
#include <cstdio>

#include <QTemporaryDir>

#include "cv-ffi/Project.hpp"
#include "project/ProjectService.hpp"
#include "project/RecentProjectsModel.hpp"
#include "ui/NewProjectDialog.hpp"
#include "ui/WelcomeDialog.hpp"

namespace editor {

namespace {

namespace project = cv_ffi::project;

// process-wide state, intentionally mutable
// NOLINTNEXTLINE(cppcoreguidelines-avoid-non-const-global-variables)
int g_failures = 0;

void Check(bool ok, const char* what)
{
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++g_failures;
    }
}

bool Contains(const QStringList& list, const QString& part)
{
    return std::ranges::any_of(list, [&](const auto& entry) { return entry.contains(part); });
}

/// Makes a file with this content (and its folders).
bool WriteFile(const QString& path, const QByteArray& content)
{
    QDir().mkpath(QFileInfo(path).absolutePath());
    QFile file(path);
    if (!file.open(QIODevice::WriteOnly)) {
        return false;
    }
    return file.write(content) == content.size();
}

// -- the New Project dialog ---------------------------------------------------------------------------------

void TestNewProjectDialog(ProjectService& service, const QString& parent)
{
    NewProjectDialog dialog(service, nullptr);
    dialog.setLocation(parent);

    Check(
        !dialog.isInputValid() && dialog.errorText().isEmpty(),
        "an empty name: Create is off and nothing is nagged about"
    );
    dialog.setProjectName("bad/name");
    Check(!dialog.isInputValid() && !dialog.errorText().isEmpty(), "a name with a slash is refused with a message");
    dialog.setProjectName("trailing.");
    Check(!dialog.isInputValid() && !dialog.errorText().isEmpty(), "a name ending in a dot is refused");
    dialog.setProjectName("My Game");
    Check(dialog.isInputValid() && dialog.errorText().isEmpty(), "a plain name is fine");
    Check(dialog.targetFolder() == QDir::cleanPath(parent + "/My Game"), "the target folder is <location>/<name>");
    dialog.setEngineVersion("1.2");
    Check(
        !dialog.isInputValid() && !dialog.errorText().isEmpty(),
        "an engine version that is not major.minor.patch is refused"
    );
    dialog.setEngineVersion("");
    Check(dialog.isInputValid(), "an empty engine version means the engine's own");
    dialog.setLocation("");
    Check(!dialog.isInputValid(), "no location: Create is off");
    dialog.setLocation(parent);

    // A folder that is in the way.
    const QString inTheWay = parent + "/Taken";
    Check(WriteFile(inTheWay + "/something.txt", "x"), "prepare a non-empty folder");
    dialog.setProjectName("Taken");
    Check(!dialog.isInputValid() && dialog.errorText().contains("not empty"), "a non-empty target folder is refused");

    // The project system has the last word: the folder fills up between the check and Create.
    dialog.setProjectName("Late");
    dialog.setPlatforms(project::ToMask(project::Platform::Linux));
    Check(dialog.isInputValid(), "the input is valid before the folder fills up");
    Check(WriteFile(parent + "/Late/surprise.txt", "x"), "the folder fills up");
    dialog.accept();
    Check(dialog.result() != QDialog::Accepted, "Create over a folder that filled up does not close the dialog");
    Check(dialog.errorText().contains("CV-PROJ-"), "and shows the project system's error with its code");
    Check(!service.isOpen(), "and no project is open");

    // The real create.
    dialog.setProjectName("Fresh Start");
    dialog.setDescription("Made by the smoke test");
    dialog.setAuthor("Ada");
    dialog.setPlatforms(project::ToMask(project::Platform::Linux) | project::ToMask(project::Platform::Android));
    Check(dialog.isInputValid(), "valid input");
    dialog.accept();
    Check(dialog.result() == QDialog::Accepted, "Create closes the dialog with Accepted");
    Check(
        service.isOpen() && service.info() && service.info()->name == "Fresh Start",
        "the project was created and is open"
    );
    Check(
        service.info() && service.info()->description == "Made by the smoke test" &&
            service.info()->author == std::optional<std::string>("Ada"),
        "with the description and author that were typed"
    );
    const auto platforms = service.buildPlatforms();
    Check(
        platforms.has_value() &&
            *platforms == (project::ToMask(project::Platform::Linux) | project::ToMask(project::Platform::Android)),
        "and build files for exactly the chosen platforms"
    );

    // The dialog renders (the layout and the styles run).
    NewProjectDialog again(service, nullptr);
    again.setLocation(parent);
    again.setProjectName("Render Me");
    again.show();
    QCoreApplication::processEvents();
    const QImage picture = again.grab().toImage();
    Check(!picture.isNull() && picture.width() > 100 && picture.height() > 100, "the New Project dialog renders");
}

// -- the Welcome dialog -------------------------------------------------------------------------------------

void TestWelcomeDialog(ProjectService& service, const QString& parent)
{
    // The project the New Project test left open is closed; the list holds it.
    Check(service.close().value_or(false), "close the project the previous test created");
    WelcomeDialog welcome(service, nullptr);
    welcome.show();
    QCoreApplication::processEvents();
    Check(welcome.recentCount() == 1, "the list shows the project that was created");
    const QImage picture = welcome.grab().toImage();
    Check(!picture.isNull() && picture.width() > 100, "the Welcome dialog renders, with a row in the list");
    welcome.setCurrentRecent(0);
    Check(welcome.currentRecent() == 0, "a row can be selected");

    // Failures stay in the dialog.
    Check(!welcome.openProject(parent + "/no-such-folder"), "opening a folder that is not there fails");
    Check(
        !welcome.statusText().isEmpty() && welcome.result() != QDialog::Accepted,
        "and the dialog says why and stays open"
    );
    Check(WriteFile(parent + "/not-a-project/readme.txt", "x"), "prepare a folder that is not a project");
    Check(!welcome.openProject(parent + "/not-a-project"), "opening a folder that is not a project fails");
    Check(
        welcome.statusText().contains("CV-PROJ-LOCATE-0001") && welcome.result() != QDialog::Accepted,
        "with the project system's code in the message"
    );
    Check(!welcome.openRecent(7), "there is no row 7");

    // A project that opens clean closes the dialog.
    Check(welcome.openRecent(0), "opening the recent project works");
    Check(
        welcome.result() == QDialog::Accepted && !welcome.isShowingWarnings(), "a clean open accepts the dialog at once"
    );
    Check(service.isOpen(), "and the project is open");

    // A project that opens with warnings: the warnings first, then Continue or Back.
    Check(service.close().value_or(false), "close it again");
    const RecentProjectsModel::Entry* newest = service.recentProjects()->entryAt(0);
    const QString root = newest != nullptr ? newest->path : QString();
    Check(QDir(root + "/Assets").removeRecursively(), "delete a tracked folder of the project");
    WelcomeDialog second(service, nullptr);
    Check(second.openProject(root), "a project with a missing tracked folder still opens");
    Check(
        second.isShowingWarnings() && second.result() != QDialog::Accepted,
        "the dialog shows the warnings instead of closing"
    );
    Check(Contains(second.shownWarnings(), "CV-PROJ-OPEN"), "a warning carries its code");
    second.show();
    QCoreApplication::processEvents();
    Check(!second.grab().toImage().isNull(), "the warnings page renders");
    second.backFromWarnings();
    Check(!second.isShowingWarnings() && !service.isOpen(), "Back closes the project and returns to the list");
    Check(second.openProject(root) && second.isShowingWarnings(), "opening it again shows the warnings again");
    second.continueWithProject();
    Check(
        second.result() == QDialog::Accepted && service.isOpen(),
        "Continue accepts the dialog and keeps the project open"
    );

    // The list: remove missing, forget, clear.
    Check(service.close().value_or(false), "close the project");
    project::CreateOptions doomed;
    doomed.name = "Doomed";
    doomed.platforms = project::ToMask(project::Platform::Linux);
    Check(service.create(parent, doomed).has_value(), "create a second project");
    Check(service.close().value_or(false), "and close it");
    WelcomeDialog lists(service, nullptr);
    Check(lists.recentCount() == 2, "two recent projects");
    Check(QDir(parent + "/Doomed").removeRecursively(), "delete the second project's folder");
    lists.show();
    QCoreApplication::processEvents(); // showing the dialog looks at the folders again
    const RecentProjectsModel* model = service.recentProjects();
    Check(
        (model->entryAt(0) != nullptr) && !model->entryAt(0)->exists, "the list marks the project whose folder is gone"
    );
    Check(!lists.grab().toImage().isNull(), "a row with a missing folder renders");
    lists.removeMissing();
    Check(
        lists.recentCount() == 1 && !lists.statusText().isEmpty(),
        "Remove missing drops exactly that project and says so"
    );
    lists.removeMissing();
    Check(
        lists.recentCount() == 1 && !lists.statusText().isEmpty(), "and again with nothing missing it changes nothing"
    );
    lists.forgetRecent(5); // no such row: nothing happens
    Check(lists.recentCount() == 1, "forgetting a row that is not there does nothing");
    lists.forgetRecent(0);
    Check(lists.recentCount() == 0, "Forget takes a project off the list");
    Check(QFileInfo::exists(root), "and does not touch the project itself");
    lists.clearRecents();
    Check(lists.recentCount() == 0 && !lists.statusText().isEmpty(), "Clear all on an empty list is harmless");
}

} // namespace

int RunWelcomeSmokeTest()
{
    g_failures = 0;
    QTemporaryDir temp;
    if (!temp.isValid()) {
        std::fprintf(stderr, "FAIL: cannot make a temporary folder\n");
        return 1;
    }
    const QString parent = QDir::cleanPath(temp.path());

    ProjectService service;
    ProjectService::RecentsSetup memory;
    memory.mode = ProjectService::RecentsMode::MemoryOnly;
    if (const auto initialized = service.initialize(memory); !initialized) {
        std::fprintf(
            stderr,
            "FAIL: cannot start the project system: %s\n",
            ErrorText(initialized.error()).toLocal8Bit().constData()
        );
        return 1;
    }

    TestNewProjectDialog(service, parent);
    TestWelcomeDialog(service, parent);

    if (g_failures != 0) {
        std::fprintf(stderr, "welcome smoke: %d check(s) failed\n", g_failures);
        return 1;
    }
    std::printf("welcome smoke: all checks passed\n");
    return 0;
}

} // namespace editor
