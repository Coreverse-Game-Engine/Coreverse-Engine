#ifndef COREVERSE_EDITOR_UI_WELCOMEDIALOG_HPP
#define COREVERSE_EDITOR_UI_WELCOMEDIALOG_HPP

#include <QDialog>
#include <QString>
#include <QStringList>

class QLabel;
class QListView;
class QListWidget;
class QPushButton;
class QStackedWidget;

namespace editor {

class ProjectService;
class RecentProjectDelegate;

/// The screen the editor starts with when no project was named on the command line: the list of recent projects, and
/// the ways to get a project - New Project, Open Folder, Open Project File. Picking a project opens it through the
/// ProjectService and closes the dialog with `Accepted`; closing the dialog any other way leaves no project open.
///
/// A project that cannot be opened is reported in the dialog with the project system's message and stable `CV-PROJ-*`
/// code, and the list stays. A project that opens *with warnings* (a missing folder, made for an older engine, a recent
/// list that could not be saved) is not closed over: the dialog shows the warnings and asks to Continue, or to go Back
/// (which closes the project again).
///
/// The VFS is not started here: the caller does that after the dialog, once, for the project that stays open.
/// Everything the buttons do is a public method, so it can be driven without clicking.
class WelcomeDialog : public QDialog
{
    Q_OBJECT

public:
    explicit WelcomeDialog(ProjectService& service, QWidget* parent = nullptr);

    // -- opening ---------------------------------------------------------------------------------------------

    /// Opens the project in `path` (a folder or its `.coreproject` file). `true` if it opened - the dialog then closes
    /// (`Accepted`) or, with warnings, shows them. `false` and the reason in statusText() if not.
    bool openProject(const QString& path);

    /// Opens the recent project in `row`; `false` if there is no such row or it cannot be opened.
    bool openRecent(int row);

    /// What happens after a project was opened by other means (for example the New Project dialog, which creates and
    /// opens one): closes with `Accepted`, or shows the warnings first.
    void finishOpen();

    /// Shows the New Project dialog; if a project was created, the same as finishOpen().
    void showNewProjectDialog();
    /// Ask for a folder / a `.coreproject` file with the system's dialog, then openProject().
    void browseForFolder();
    void browseForProjectFile();

    // -- the list --------------------------------------------------------------------------------------------

    void setCurrentRecent(int row);
    [[nodiscard]] int currentRecent() const;
    [[nodiscard]] int recentCount() const;
    /// Takes the recent project in `row` out of the list (the project itself is untouched).
    void forgetRecent(int row);
    /// Empties the list. (The "Clear all" button asks first; this does not.)
    void clearRecents();
    /// Takes the projects whose folder is gone out of the list.
    void removeMissing();

    // -- the warnings page ------------------------------------------------------------------------------------

    [[nodiscard]] bool isShowingWarnings() const;
    [[nodiscard]] const QStringList& shownWarnings() const noexcept
    {
        return m_warnings;
    }
    /// Closes with `Accepted`, keeping the open project.
    void continueWithProject();
    /// Closes the project again and goes back to the list.
    void backFromWarnings();

    /// The message under the list: the last failure (or result), empty if none.
    [[nodiscard]] QString statusText() const;

protected:
    void showEvent(QShowEvent* event) override;

private slots:
    void updateRecentState();
    void onClearClicked();

private:
    void setStatus(const QString& text, bool isError);
    void showWarnings();
    /// The warnings of the project that was just opened, as text: the project system's, and what only `info()` says.
    [[nodiscard]] QStringList collectWarnings() const;

    ProjectService& m_service;
    QStackedWidget* m_pages = nullptr;
    QListView* m_list = nullptr;
    RecentProjectDelegate* m_delegate = nullptr;
    QLabel* m_emptyLabel = nullptr;
    QLabel* m_status = nullptr;
    QPushButton* m_openButton = nullptr;
    QPushButton* m_forgetButton = nullptr;
    QPushButton* m_removeMissingButton = nullptr;
    QPushButton* m_clearButton = nullptr;
    QLabel* m_warningsTitle = nullptr;
    QListWidget* m_warningsList = nullptr;
    QStringList m_warnings;
};

} // namespace editor

#endif // COREVERSE_EDITOR_UI_WELCOMEDIALOG_HPP
