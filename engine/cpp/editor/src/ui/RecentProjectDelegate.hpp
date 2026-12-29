#ifndef COREVERSE_EDITOR_UI_RECENTPROJECTDELEGATE_HPP
#define COREVERSE_EDITOR_UI_RECENTPROJECTDELEGATE_HPP

#include <QStyledItemDelegate>

namespace editor {

/// Draws a row of the recent-projects list (RecentProjectsModel): the name in bold, the folder under it (elided in the
/// middle, in a softer colour), when the project was last opened on the right, and a "folder not found" mark in place
/// of the time when the folder is gone. It uses the palette, so it follows the light or dark theme.
class RecentProjectDelegate : public QStyledItemDelegate
{
    Q_OBJECT

public:
    explicit RecentProjectDelegate(QObject* parent = nullptr);

    void paint(QPainter* painter, const QStyleOptionViewItem& option, const QModelIndex& index) const override;
    [[nodiscard]] QSize sizeHint(const QStyleOptionViewItem& option, const QModelIndex& index) const override;
};

} // namespace editor

#endif // COREVERSE_EDITOR_UI_RECENTPROJECTDELEGATE_HPP
