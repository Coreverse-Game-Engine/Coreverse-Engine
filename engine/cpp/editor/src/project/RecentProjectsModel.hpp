#ifndef COREVERSE_EDITOR_PROJECT_RECENTPROJECTSMODEL_HPP
#define COREVERSE_EDITOR_PROJECT_RECENTPROJECTSMODEL_HPP

#include <QAbstractListModel>
#include <QDateTime>
#include <QHash>
#include <QList>
#include <QString>

namespace editor {

/// The list of recent projects as a Qt model (a flat list, newest first), for the welcome screen and the "Open Recent"
/// menu. It holds plain values and knows nothing about the project system: ProjectService fills it with setEntries()
/// every time the list changes.
///
/// Roles: `Qt::DisplayRole` is the project's name and `Qt::ToolTipRole` its folder; the custom roles below give the
/// rest (and are what a QML or delegate-based view asks for by name, see roleNames()).
class RecentProjectsModel : public QAbstractListModel
{
    Q_OBJECT

public:
    // Qt item roles are plain ints
    // NOLINTNEXTLINE(cppcoreguidelines-use-enum-class)
    enum Role {
        IdRole = Qt::UserRole + 1, ///< QString: the project's id (a UUID).
        NameRole,                  ///< QString: the name the project had when it was last opened.
        PathRole,                  ///< QString: the project folder, as it was opened.
        LastOpenedRole,            ///< QDateTime: when it was last opened; invalid if unknown.
        ExistsRole,                ///< bool: the folder is there (checked when the list was last set).
    };
    Q_ENUM(Role)

    struct Entry {
        QString id;
        QString name;
        QString path;
        QDateTime lastOpened;
        bool exists = true;

        friend bool operator==(const Entry&, const Entry&) = default;
    };

    explicit RecentProjectsModel(QObject* parent = nullptr);

    [[nodiscard]] int rowCount(const QModelIndex& parent = QModelIndex()) const override;
    [[nodiscard]] QVariant data(const QModelIndex& index, int role = Qt::DisplayRole) const override;
    [[nodiscard]] QHash<int, QByteArray> roleNames() const override;

    /// Replaces the whole list. A list that is equal to the current one changes nothing (no reset, so a view keeps its
    /// selection and scroll position when an unrelated event refreshed the list).
    void setEntries(QList<Entry> entries);

    [[nodiscard]] const QList<Entry>& entries() const noexcept
    {
        return m_entries;
    }

    /// The entry in `row`, or null if there is no such row.
    [[nodiscard]] const Entry* entryAt(int row) const noexcept;

    /// The row of the project with this id, or -1.
    [[nodiscard]] int rowOfId(const QString& id) const noexcept;

private:
    QList<Entry> m_entries;
};

} // namespace editor

#endif // COREVERSE_EDITOR_PROJECT_RECENTPROJECTSMODEL_HPP
