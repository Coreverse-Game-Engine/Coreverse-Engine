#ifndef COREVERSE_EDITOR_UI_PROJECTSETTINGSDIALOG_HPP
#define COREVERSE_EDITOR_UI_PROJECTSETTINGSDIALOG_HPP

#include <QDialog>
#include <QHash>
#include <QList>
#include <QMap>
#include <QString>
#include <QStringList>
#include <optional>

#include "cv-ffi/Project.hpp"

class QCheckBox;
class QComboBox;
class QDialogButtonBox;
class QLabel;
class QLineEdit;
class QListWidget;
class QPlainTextEdit;
class QPushButton;
class QTabWidget;

namespace editor {

class ProjectService;

/// "Project Settings": everything about the open project that can be edited, in tabs - each tab is one file of the
/// project.
///
///  * **General**: the manifest (`<name>.coreproject`): the description and the author (the name is the folder name and
///  cannot be
///    changed here).
///  * **Project**: `Config/Project.json`, shared by everyone who works on the project: the startup scene, the default
///  platform and
///    the packages in use.
///  * **My settings**: `Config/User.json`, one person's overrides, kept out of version control: the startup scene and
///  the default
///    platform (empty means "use the project's").
///  * **Effective**: what the editor actually uses (the user's values on top of the project's), read-only.
///  * **Build**: the `Build/<Platform>/Build.toml` of each platform the project prepared: optimization, target triple,
///  output folder
///    and output name.
///
/// **Save** writes every tab that was changed, each through the ProjectService (so the project events follow and the
/// rest of the editor - the Project dock, for one - refreshes), and leaves the dialog open. A tab that cannot be saved
/// keeps its edits: the project system's message (with its stable `CV-PROJ-*` code) is shown under that tab and, when
/// the error names the field
/// (`invalid project <field>: <reason>`), the field is marked, so the other tabs can still be saved and the wrong value
/// corrected.
/// **Revert** goes back to what is in the files. Closing with unsaved edits asks first.
///
/// The dialog belongs to the project that was open when it was created (the project the editor process is for); it
/// never switches to another one.
class ProjectSettingsDialog : public QDialog
{
    Q_OBJECT

public:
    enum class Tab { General = 0, Project = 1, User = 2, Effective = 3, Build = 4 };

    /// A project must be open in `service`.
    explicit ProjectSettingsDialog(ProjectService& service, QWidget* parent = nullptr);

    // -- General ---------------------------------------------------------------------------------------------
    void setDescription(const QString& text);
    void setAuthor(const QString& text);
    [[nodiscard]] QString description() const;
    [[nodiscard]] QString author() const;
    [[nodiscard]] QString projectName() const;

    // -- Project settings (Config/Project.json) ---------------------------------------------------------------
    void setProjectStartupScene(const QString& scene);
    void setProjectDefaultPlatform(std::optional<cv_ffi::project::Platform> platform);
    void setProjectPackages(const QStringList& packages);
    [[nodiscard]] QString projectStartupScene() const;
    [[nodiscard]] std::optional<cv_ffi::project::Platform> projectDefaultPlatform() const;
    [[nodiscard]] QStringList projectPackages() const;

    // -- My settings (Config/User.json) -----------------------------------------------------------------------
    void setUserStartupScene(const QString& scene);
    void setUserDefaultPlatform(std::optional<cv_ffi::project::Platform> platform);
    [[nodiscard]] QString userStartupScene() const;
    [[nodiscard]] std::optional<cv_ffi::project::Platform> userDefaultPlatform() const;

    // -- Effective ---------------------------------------------------------------------------------------------
    [[nodiscard]] QString effectiveText() const;

    // -- Build ---------------------------------------------------------------------------------------------------
    /// The platforms that have a build configuration, in the order of the combo box.
    [[nodiscard]] QList<cv_ffi::project::Platform> buildPlatforms() const;
    /// Shows the configuration of `platform`; edits of the one that was shown are kept. `false` if it has none.
    bool selectBuildPlatform(cv_ffi::project::Platform platform);
    [[nodiscard]] std::optional<cv_ffi::project::Platform> currentBuildPlatform() const;
    void setBuildOptimization(cv_ffi::project::Optimization optimization);
    void setBuildTargetTriple(const QString& triple);
    void setBuildOutputDir(const QString& dir);
    /// Empty means "the project's name".
    void setBuildOutputName(const QString& name);
    [[nodiscard]] cv_ffi::project::Optimization buildOptimization() const;
    [[nodiscard]] QString buildTargetTriple() const;
    [[nodiscard]] QString buildOutputDir() const;
    [[nodiscard]] QString buildOutputName() const;

    // -- saving --------------------------------------------------------------------------------------------------
    /// Whether any tab has edits that are not saved.
    [[nodiscard]] bool isDirty() const;
    /// Which tabs have unsaved edits.
    [[nodiscard]] QList<Tab> dirtyTabs() const;
    /// What the Save button does: writes every changed tab. `true` if everything that was changed is saved (also when
    /// nothing was).
    bool save();
    /// What the Revert button does: every tab goes back to what is in the files; errors are cleared.
    void revert();

    /// The message under a tab: why it could not be saved. Empty if it can.
    [[nodiscard]] QString tabError(Tab tab) const;
    /// The reason the project system gave for a field (`startup_scene`, `packages`, `target_triple`, ...) of a tab, or
    /// empty.
    [[nodiscard]] QString fieldError(Tab tab, const QString& field) const;
    /// What the last save did, in words.
    [[nodiscard]] QString statusText() const;

    void setCurrentTab(Tab tab);
    [[nodiscard]] Tab currentTab() const;

    /// Asks (when there are unsaved edits) before closing; `false` to keep the dialog open.
    void reject() override;

    /// Whether `reject()` asks about unsaved edits. On by default; a test turns it off.
    void setConfirmDiscard(bool confirm) noexcept
    {
        m_confirmDiscard = confirm;
    }

private slots:
    void onBuildPlatformChanged(int index);
    void onProjectEvent(const QString& projectId);
    void addPackage();
    void removePackage();

private:
    struct GeneralState {
        QString description;
        QString author;
        friend bool operator==(const GeneralState&, const GeneralState&) = default;
    };
    struct SettingsState {
        QString scene;
        int platform = -1; ///< A cv_ffi::project::Platform number, or -1 for none.
        QStringList packages;
        friend bool operator==(const SettingsState&, const SettingsState&) = default;
    };
    struct BuildState {
        int optimization = 0;
        QString triple;
        QString dir;
        QString name;
        friend bool operator==(const BuildState&, const BuildState&) = default;
    };

    // reading and writing the widgets
    [[nodiscard]] GeneralState readGeneral() const;
    void writeGeneral(const GeneralState& state);
    [[nodiscard]] SettingsState readProjectSettings() const;
    void writeProjectSettings(const SettingsState& state);
    [[nodiscard]] SettingsState readUserSettings() const;
    void writeUserSettings(const SettingsState& state);
    [[nodiscard]] BuildState readBuild() const;
    void writeBuild(const BuildState& state);
    /// Keeps what is in the build widgets as the edit of the platform that is shown.
    void stashBuildEdit();

    // loading from the project
    void loadAll();
    void loadEffective();
    [[nodiscard]] bool loadBuildConfigs();

    // saving, one tab each; false (with the error shown) if it failed
    bool saveGeneral();
    bool saveSettings(cv_ffi::project::SettingsKind kind);
    bool saveBuild();

    // errors
    /// An edit in `tab`: its errors are stale now, and the dirty marks may change.
    void onEdited(Tab tab);
    void clearErrors(Tab tab);
    void showError(Tab tab, const cv_ffi::project::Error& error);
    [[nodiscard]] QWidget* fieldWidget(Tab tab, const QString& field) const;
    void refreshDirtyMarks();
    void setStatus(const QString& text, bool isError);

    ProjectService& m_service;
    QString m_projectId;
    QString m_projectName;
    bool m_confirmDiscard = true;
    bool m_loading = false; ///< Widgets are being filled in: edits are not edits.

    QTabWidget* m_tabs = nullptr;
    // General
    QLabel* m_nameLabel = nullptr;
    QLineEdit* m_description = nullptr;
    QLineEdit* m_author = nullptr;
    // Project
    QLineEdit* m_projectScene = nullptr;
    QComboBox* m_projectPlatform = nullptr;
    QListWidget* m_packages = nullptr;
    // User
    QLineEdit* m_userScene = nullptr;
    QComboBox* m_userPlatform = nullptr;
    // Effective
    QPlainTextEdit* m_effective = nullptr;
    // Build
    QComboBox* m_buildPlatform = nullptr;
    QComboBox* m_buildOptimization = nullptr;
    QLineEdit* m_buildTriple = nullptr;
    QLineEdit* m_buildDir = nullptr;
    QLineEdit* m_buildName = nullptr;
    QLabel* m_buildNone = nullptr;
    // per tab: the error label
    QHash<int, QLabel*> m_errorLabels;
    QLabel* m_status = nullptr;
    QDialogButtonBox* m_buttons = nullptr;

    // what is in the files, and what was edited
    GeneralState m_loadedGeneral;
    SettingsState m_loadedProject;
    SettingsState m_loadedUser;
    QMap<int, BuildState> m_loadedBuild; ///< By platform number.
    QMap<int, BuildState> m_editedBuild; ///< The edits of the platforms that were shown; compared with m_loadedBuild.
    int m_shownBuildPlatform = -1;

    // errors by tab and field
    QHash<QString, QString> m_fieldErrors; ///< "<tab>/<field>" -> reason
    QHash<int, QString> m_tabErrors;
};

} // namespace editor

#endif // COREVERSE_EDITOR_UI_PROJECTSETTINGSDIALOG_HPP
