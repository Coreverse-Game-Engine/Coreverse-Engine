#ifndef COREVERSE_EDITOR_UI_PROJECTPANEL_HPP
#define COREVERSE_EDITOR_UI_PROJECTPANEL_HPP

#include <QDockWidget>
#include <QModelIndex>
#include <QString>
#include <QStringList>

class QLabel;
class QStandardItem;
class QStandardItemModel;
class QTreeView;

namespace editor {

class ProjectService;

/// The "Project" dock: what the open project is (name, engine version, author, description, folder, id, how many
/// warnings it opened with) and its folders as a tree - Assets, Config, Mods, Packages, Source, Build, Cache, Logs and
/// Temp - listed through the VFS (cv_ffi::vfs::ListDir), one level at a time, when a folder is expanded.
///
/// The panel belongs to the project the editor *process* was started for - the one the VFS serves. It takes that
/// project's information when it is built and keeps it: events about another project (the New Project dialog creates
/// and so opens a new project in the project manager just before the editor restarts for it) do not change it, because
/// the tree would then show the old project's files under the new name. Only a saved manifest of its own project
/// refreshes the text.
///
/// Needs the VFS to be started to list anything; without it the folders show as unavailable.
class ProjectPanel : public QDockWidget
{
    Q_OBJECT

public:
    /// The project must be open in `service` when the panel is built.
    explicit ProjectPanel(ProjectService& service, QWidget* parent = nullptr);

    [[nodiscard]] const QString& projectId() const noexcept
    {
        return m_projectId;
    }
    [[nodiscard]] QString projectName() const;
    [[nodiscard]] QString folderText() const;
    [[nodiscard]] QString warningsText() const;

    // The tree (also how a test looks at it).
    [[nodiscard]] QStandardItemModel* model() const noexcept
    {
        return m_model;
    }
    [[nodiscard]] QTreeView* tree() const noexcept
    {
        return m_tree;
    }
    /// The names of the top-level folders, in order.
    [[nodiscard]] QStringList rootNames() const;
    /// The names of the children of `parent` (the empty index is the top level); folders first, then files, each
    /// sorted. Only what has been listed: expand() lists a folder.
    [[nodiscard]] QStringList childNames(const QModelIndex& parent) const;
    [[nodiscard]] QModelIndex indexOf(const QModelIndex& parent, const QString& name) const;
    /// Lists the folder if it was not yet and expands it in the view.
    void expand(const QModelIndex& index);
    /// Whether the folder could be listed (false for a root the VFS cannot list, for example a generated folder that is
    /// not there yet).
    [[nodiscard]] static bool isAvailable(const QModelIndex& index);

public slots:
    /// Forgets what was listed and starts the tree over (the folders on disk may have changed).
    void refreshTree();

private:
    void takeSnapshot();
    void updateTexts();
    static void populate(QStandardItem* item);
    void buildTree();

    ProjectService& m_service;
    QString m_projectId;
    // What the panel shows, as it was when the project was opened (and the manifest changes of that project).
    QString m_name;
    QString m_engineVersion;
    bool m_engineOlder = false;
    QString m_author;
    QString m_description;
    QString m_folder;
    QStringList m_warnings;

    QLabel* m_nameLabel = nullptr;
    QLabel* m_engineLabel = nullptr;
    QLabel* m_authorLabel = nullptr;
    QLabel* m_descriptionLabel = nullptr;
    QLabel* m_folderLabel = nullptr;
    QLabel* m_idLabel = nullptr;
    QLabel* m_warningsLabel = nullptr;
    QTreeView* m_tree = nullptr;
    QStandardItemModel* m_model = nullptr;
};

} // namespace editor

#endif // COREVERSE_EDITOR_UI_PROJECTPANEL_HPP
