#ifndef COREVERSE_EDITOR_UI_NEWPROJECTDIALOG_HPP
#define COREVERSE_EDITOR_UI_NEWPROJECTDIALOG_HPP

#include <QDialog>
#include <QList>
#include <QString>

#include "cv-ffi/Project.hpp"

class QCheckBox;
class QDialogButtonBox;
class QLabel;
class QLineEdit;
class QPushButton;

namespace editor {

class ProjectService;

/// The "New Project" dialog: name, folder to create it in, description, author, the platforms to prepare build files
/// for and (optionally) the engine version the project is made for. "Create" creates the project through the
/// ProjectService - which also opens it - and closes the dialog; a failure (the project system's error, with its stable
/// `CV-PROJ-*` code) is shown in the dialog, which stays open so the input can be corrected.
///
/// The input is checked while it is typed: the name must be a legal folder name, the engine version
/// `major.minor.patch`, and the folder the project would be created in must not already hold something. That check only
/// decides whether "Create" is enabled; the project system has the last word.
class NewProjectDialog : public QDialog
{
    Q_OBJECT

public:
    explicit NewProjectDialog(ProjectService& service, QWidget* parent = nullptr);

    // The fields (also how a test fills the dialog in).
    void setProjectName(const QString& name);
    void setLocation(const QString& folder);
    void setDescription(const QString& text);
    void setAuthor(const QString& text);
    /// Empty means "the version of this engine".
    void setEngineVersion(const QString& version);
    void setPlatforms(cv_ffi::project::PlatformMask platforms);

    [[nodiscard]] QString projectName() const;
    [[nodiscard]] QString location() const;
    [[nodiscard]] cv_ffi::project::PlatformMask platforms() const;

    /// `<location>/<name>`, the folder the project would be created in; empty while the name or location is.
    [[nodiscard]] QString targetFolder() const;

    /// Whether "Create" is enabled: the input is valid and the target folder is free.
    [[nodiscard]] bool isInputValid() const;

    /// The message under the form: what is wrong with the input, or why the last create failed. Empty if nothing is.
    [[nodiscard]] QString errorText() const;

    /// Creates the project and closes the dialog, or shows why not. (This is what "Create" does.)
    void accept() override;

private slots:
    void browseForLocation();
    void updateState();

private:
    /// What is wrong with the typed values (not looking at the file system); empty if nothing, or if the name is only
    /// not filled in yet (no message, but "Create" stays disabled).
    [[nodiscard]] QString textProblem(bool* complete) const;
    /// Why the target folder cannot be used, or empty.
    [[nodiscard]] QString folderProblem() const;
    [[nodiscard]] cv_ffi::project::CreateOptions options() const;

    ProjectService& m_service;
    QLineEdit* m_name = nullptr;
    QLineEdit* m_location = nullptr;
    QLineEdit* m_description = nullptr;
    QLineEdit* m_author = nullptr;
    QLineEdit* m_engineVersion = nullptr;
    QList<QCheckBox*> m_platformBoxes; // in the order of platformOrder() in the .cpp
    QLabel* m_preview = nullptr;
    QLabel* m_error = nullptr;
    QDialogButtonBox* m_buttons = nullptr;
    QString m_createError; // the last failed create, until the input changes
};

} // namespace editor

#endif // COREVERSE_EDITOR_UI_NEWPROJECTDIALOG_HPP
