#include "SettingsSmokeTest.hpp"

#include <QCoreApplication>
#include <QDir>
#include <QImage>
#include <QString>
#include <QStringList>
#include <cstdio>

#include <QTemporaryDir>

#include "cv-ffi/Project.hpp"
#include "project/ProjectService.hpp"
#include "ui/ProjectSettingsDialog.hpp"

namespace editor {

namespace {

namespace project = cv_ffi::project;
using project::Platform;
using Tab = ProjectSettingsDialog::Tab;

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

bool OnlyDirty(const ProjectSettingsDialog& dialog, Tab tab)
{
    return dialog.dirtyTabs() == QList<Tab>{tab};
}

} // namespace

// TODO: split this function
// NOLINTNEXTLINE(readability-function-cognitive-complexity)
int RunSettingsSmokeTest()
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
    project::CreateOptions options;
    options.name = "Settings Project";
    options.description = "Before";
    options.author = "Ada";
    options.platforms = project::ToMask(Platform::Linux) | project::ToMask(Platform::Windows);
    if (const auto created = service.create(parent, options); !created) {
        std::fprintf(
            stderr, "FAIL: cannot create the project: %s\n", ErrorText(created.error()).toLocal8Bit().constData()
        );
        return 1;
    }

    int manifestSaved = 0;
    int settingsSaved = 0;
    int userSettingsSaved = 0;
    int buildConfigSaved = 0;
    QObject::connect(&service, &ProjectService::manifestSaved, &service, [&] { ++manifestSaved; });
    QObject::connect(&service, &ProjectService::settingsSaved, &service, [&] { ++settingsSaved; });
    QObject::connect(&service, &ProjectService::userSettingsSaved, &service, [&] { ++userSettingsSaved; });
    QObject::connect(&service, &ProjectService::buildConfigSaved, &service, [&] { ++buildConfigSaved; });

    ProjectSettingsDialog dialog(service);
    dialog.setConfirmDiscard(false);

    // -- what the dialog shows when it opens ------------------------------------------------------------------
    Check(dialog.projectName() == "Settings Project", "the name");
    Check(dialog.description() == "Before" && dialog.author() == "Ada", "the manifest's description and author");
    Check(!dialog.isDirty(), "nothing is changed yet");
    Check(
        dialog.buildPlatforms() == QList<Platform>({Platform::Windows, Platform::Linux}),
        "the build tab lists the project's platforms"
    );
    Check(dialog.currentBuildPlatform() == Platform::Windows, "and shows the first");
    Check(dialog.effectiveText().contains("Startup scene: (none)"), "the effective settings start with the defaults");
    Check(dialog.save() && dialog.statusText().contains("Nothing to save"), "saving nothing is fine and says so");

    // -- General ---------------------------------------------------------------------------------------------------
    dialog.setDescription("After");
    dialog.setAuthor("Grace");
    Check(OnlyDirty(dialog, Tab::General), "editing the manifest fields marks the General tab");
    Check(dialog.save(), "save the manifest");
    Check(dialog.statusText().contains("Saved: General"), "and say what was saved");
    Check(!dialog.isDirty(), "nothing is unsaved afterwards");
    Check(
        service.info() && service.info()->description == "After" &&
            service.info()->author == std::optional<std::string>("Grace"),
        "the project has the new description and author"
    );
    Check(manifestSaved == 1, "one manifestSaved event");
    dialog.setAuthor("");
    Check(dialog.save() && service.info() && !service.info()->author.has_value(), "an empty author removes it");

    // -- Project settings ------------------------------------------------------------------------------------
    dialog.setProjectStartupScene("Scenes/Main.scene");
    dialog.setProjectDefaultPlatform(Platform::Linux);
    dialog.setProjectPackages({"core-ui", "physics"});
    Check(OnlyDirty(dialog, Tab::Project), "editing the project settings marks the Project tab");
    Check(dialog.save(), "save the project settings");
    const auto projectSettings = service.loadSettings(project::SettingsKind::Project);
    Check(
        projectSettings.has_value() &&
            projectSettings->startupScene == std::optional<std::string>("Scenes/Main.scene") &&
            projectSettings->defaultPlatform == Platform::Linux &&
            projectSettings->packages == std::vector<std::string>({"core-ui", "physics"}),
        "the project settings are in the file"
    );
    Check(settingsSaved == 1 && userSettingsSaved == 0, "one settingsSaved event, no user one");
    Check(
        dialog.effectiveText().contains("Scenes/Main.scene") && dialog.effectiveText().contains("Linux") &&
            dialog.effectiveText().contains("core-ui, physics"),
        "the effective settings follow"
    );

    // -- My settings -----------------------------------------------------------------------------------------
    dialog.setUserStartupScene("Scenes/Sandbox.scene");
    dialog.setUserDefaultPlatform(Platform::Windows);
    Check(OnlyDirty(dialog, Tab::User), "editing my settings marks the My settings tab");
    Check(dialog.save(), "save my settings");
    const auto userSettings = service.loadSettings(project::SettingsKind::User);
    Check(
        userSettings.has_value() && userSettings->startupScene == std::optional<std::string>("Scenes/Sandbox.scene") &&
            userSettings->defaultPlatform == Platform::Windows,
        "my settings are in the file"
    );
    Check(userSettingsSaved == 1, "one userSettingsSaved event");
    Check(
        dialog.effectiveText().contains("Sandbox") && dialog.effectiveText().contains("Windows") &&
            dialog.effectiveText().contains("core-ui, physics"),
        "my values win in the effective settings and the project's packages stay"
    );

    // -- a value the project system refuses -------------------------------------------------------------------------
    dialog.setProjectStartupScene("../outside.scene");
    Check(!dialog.save(), "a scene outside Assets is refused");
    Check(dialog.tabError(Tab::Project).contains("CV-PROJ-FIELD-0001"), "the tab shows the stable code");
    Check(!dialog.fieldError(Tab::Project, "startup_scene").isEmpty(), "the wrong field is the startup scene");
    Check(
        dialog.currentTab() == Tab::Project && dialog.statusText().contains("Not saved"),
        "the dialog shows that tab and says what failed"
    );
    Check(dialog.isDirty(), "the edit stays in the dialog");
    const auto unchanged = service.loadSettings(project::SettingsKind::Project);
    Check(
        unchanged.has_value() && unchanged->startupScene == std::optional<std::string>("Scenes/Main.scene"),
        "and nothing was written"
    );
    dialog.setProjectStartupScene("Scenes/Other.scene");
    Check(
        dialog.tabError(Tab::Project).isEmpty() && dialog.fieldError(Tab::Project, "startup_scene").isEmpty(),
        "editing the tab clears its errors"
    );
    Check(dialog.save(), "the corrected value is saved");

    dialog.setProjectPackages({"a", "a"});
    Check(
        !dialog.save() && !dialog.fieldError(Tab::Project, "packages").isEmpty(),
        "a package listed twice marks the packages"
    );
    dialog.revert();
    Check(
        !dialog.isDirty() && dialog.projectPackages() == QStringList({"core-ui", "physics"}) &&
            dialog.tabError(Tab::Project).isEmpty(),
        "Revert goes back to the files and clears the errors"
    );
    Check(dialog.projectStartupScene() == "Scenes/Other.scene", "with what was saved last");

    // -- a tab that fails does not stop the others ----------------------------------------------------------------
    dialog.setDescription("Partial");
    dialog.setUserStartupScene("../bad");
    Check(!dialog.save(), "one tab fails");
    Check(service.info() && service.info()->description == "Partial", "the other tab was saved");
    Check(
        dialog.statusText().contains("Saved: General") && dialog.statusText().contains("Not saved: My settings"),
        "the status says both"
    );
    Check(
        dialog.currentTab() == Tab::User && !dialog.fieldError(Tab::User, "startup_scene").isEmpty(),
        "and the failed tab is shown with its field marked"
    );
    Check(OnlyDirty(dialog, Tab::User), "only the failed tab keeps its edits");
    dialog.revert();

    // -- Build -----------------------------------------------------------------------------------------------------
    Check(
        dialog.selectBuildPlatform(Platform::Linux) && !dialog.selectBuildPlatform(Platform::MacOS),
        "only the project's platforms can be shown"
    );
    Check(
        !dialog.buildTargetTriple().isEmpty() && !dialog.buildOutputDir().isEmpty(),
        "a configuration has a triple and an output folder"
    );
    dialog.setBuildOptimization(project::Optimization::Release);
    dialog.setBuildOutputName("MyGame");
    dialog.selectBuildPlatform(Platform::Windows);
    dialog.setBuildOutputDir("out/win");
    dialog.selectBuildPlatform(Platform::Linux);
    Check(
        dialog.buildOptimization() == project::Optimization::Release && dialog.buildOutputName() == "MyGame",
        "edits of a platform survive switching to another and back"
    );
    Check(OnlyDirty(dialog, Tab::Build), "the Build tab is marked");
    const int savedBefore = buildConfigSaved;
    Check(dialog.save(), "save both platforms");
    // cppcheck-suppress duplicateExpression
    Check(buildConfigSaved - savedBefore == 2, "one buildConfigSaved event per changed platform");
    const auto linux = service.loadBuildConfig(Platform::Linux);
    const auto windows = service.loadBuildConfig(Platform::Windows);
    Check(
        linux.has_value() && linux->optimization == project::Optimization::Release &&
            linux->outputName == std::optional<std::string>("MyGame"),
        "the Linux configuration is in the file"
    );
    Check(windows.has_value() && windows->outputDir == "out/win", "and the Windows one");

    dialog.setBuildTargetTriple("bad triple!");
    Check(
        !dialog.save() && !dialog.fieldError(Tab::Build, "target_triple").isEmpty() &&
            dialog.currentTab() == Tab::Build,
        "a target triple with a space is refused and marked"
    );
    dialog.revert();
    dialog.selectBuildPlatform(Platform::Windows);
    dialog.setBuildOutputDir("../escape");
    dialog.selectBuildPlatform(Platform::Linux);
    Check(!dialog.save(), "an output folder that leaves Build/<Platform> is refused");
    Check(
        dialog.currentBuildPlatform() == Platform::Windows && !dialog.fieldError(Tab::Build, "output_dir").isEmpty(),
        "and the dialog shows the platform it is about, with the field marked"
    );
    dialog.revert();
    Check(!dialog.isDirty(), "Revert drops every edit");

    // -- the dialog renders --------------------------------------------------------------------------------------
    dialog.show();
    QCoreApplication::processEvents();
    for (const Tab tab : {Tab::General, Tab::Project, Tab::User, Tab::Effective, Tab::Build}) {
        dialog.setCurrentTab(tab);
        QCoreApplication::processEvents();
        const QImage picture = dialog.grab().toImage();
        Check(!picture.isNull() && picture.width() > 100, "a tab renders");
    }

    if (g_failures != 0) {
        std::fprintf(stderr, "settings smoke: %d check(s) failed\n", g_failures);
        return 1;
    }
    std::printf("settings smoke: all checks passed\n");
    return 0;
}

} // namespace editor
