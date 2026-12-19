#include "project/RecentProjectsModel.hpp"

#include <QByteArray>
#include <QVariant>
#include <utility>

namespace editor {

RecentProjectsModel::RecentProjectsModel(QObject* parent) : QAbstractListModel(parent) {}

int RecentProjectsModel::rowCount(const QModelIndex& parent) const
{
    // A list has no children: only the invisible root has rows.
    return parent.isValid() ? 0 : static_cast<int>(m_entries.size());
}

QVariant RecentProjectsModel::data(const QModelIndex& index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid | CheckIndexOption::ParentIsInvalid)) {
        return {};
    }
    const Entry& entry = m_entries.at(index.row());
    switch (role) {
        case Qt::DisplayRole:
        case NameRole:
            return entry.name;
        case Qt::ToolTipRole:
        case PathRole:
            return entry.path;
        case IdRole:
            return entry.id;
        case LastOpenedRole:
            return entry.lastOpened;
        case ExistsRole:
            return entry.exists;
        default:
            return {};
    }
}

QHash<int, QByteArray> RecentProjectsModel::roleNames() const
{
    QHash<int, QByteArray> names = QAbstractListModel::roleNames();
    names.insert(IdRole, "id");
    names.insert(NameRole, "name");
    names.insert(PathRole, "path");
    names.insert(LastOpenedRole, "lastOpened");
    names.insert(ExistsRole, "exists");
    return names;
}

void RecentProjectsModel::setEntries(QList<Entry> entries)
{
    if (entries == m_entries) {
        return;
    }
    beginResetModel();
    m_entries = std::move(entries);
    endResetModel();
}

const RecentProjectsModel::Entry* RecentProjectsModel::entryAt(int row) const noexcept
{
    return row >= 0 && row < m_entries.size() ? &m_entries.at(row) : nullptr;
}

int RecentProjectsModel::rowOfId(const QString& id) const noexcept
{
    for (int row = 0; row < m_entries.size(); ++row) {
        if (m_entries.at(row).id == id) {
            return row;
        }
    }
    return -1;
}

} // namespace editor
