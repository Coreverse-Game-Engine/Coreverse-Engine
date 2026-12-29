#include "ui/RecentProjectDelegate.hpp"

#include <QApplication>
#include <QColor>
#include <QDateTime>
#include <QFont>
#include <QFontMetrics>
#include <QLocale>
#include <QPainter>
#include <QPalette>
#include <QRect>
#include <QStyle>
#include <QStyleOptionViewItem>
#include <algorithm>

#include "project/RecentProjectsModel.hpp"

namespace editor {

namespace {

constexpr int kPaddingX = 10;
constexpr int kPaddingY = 6;
constexpr int kLineGap = 2;

} // namespace

RecentProjectDelegate::RecentProjectDelegate(QObject* parent) : QStyledItemDelegate(parent) {}

QSize RecentProjectDelegate::sizeHint(const QStyleOptionViewItem& option, const QModelIndex& /*index*/) const
{
    QFont bold = option.font;
    bold.setBold(true);
    const int nameHeight = QFontMetrics(bold).height();
    const int pathHeight = QFontMetrics(option.font).height();
    return {option.rect.width(), nameHeight + kLineGap + pathHeight + (2 * kPaddingY)};
}

void RecentProjectDelegate::paint(QPainter* painter, const QStyleOptionViewItem& option, const QModelIndex& index) const
{
    QStyleOptionViewItem opt = option;
    initStyleOption(&opt, index);
    opt.text.clear(); // the background and the selection are the style's; the text is drawn below
    const QWidget* widget = option.widget;
    QStyle* style = widget != nullptr ? widget->style() : QApplication::style();
    style->drawControl(QStyle::CE_ItemViewItem, &opt, painter, widget);

    const bool selected = (opt.state & QStyle::State_Selected) != 0;
    const bool exists = index.data(RecentProjectsModel::ExistsRole).toBool();
    const QColor mainColor = selected ? opt.palette.highlightedText().color() : opt.palette.text().color();
    QColor softColor = mainColor;
    softColor.setAlphaF(0.65F);
    const QColor warningColor = selected ? mainColor : QColor(200, 70, 60);

    const QRect area = opt.rect.adjusted(kPaddingX, kPaddingY, -kPaddingX, -kPaddingY);
    QFont boldFont = opt.font;
    boldFont.setBold(true);
    const QFontMetrics boldMetrics(boldFont);
    const QFontMetrics metrics(opt.font);

    // Right column: when it was last opened, or the reason it cannot be opened.
    QString right;
    QColor rightColor = softColor;
    if (!exists) {
        right = tr("Folder not found");
        rightColor = warningColor;
    } else {
        const QDateTime opened = index.data(RecentProjectsModel::LastOpenedRole).toDateTime();
        if (opened.isValid()) {
            right = QLocale().toString(opened.toLocalTime(), QLocale::ShortFormat);
        }
    }
    const int rightWidth = right.isEmpty() ? 0 : metrics.horizontalAdvance(right);

    painter->save();
    painter->setClipRect(opt.rect);

    const QRect nameRect(
        area.left(), area.top(), std::max(0, area.width() - rightWidth - kPaddingX), boldMetrics.height()
    );
    painter->setFont(boldFont);
    painter->setPen(exists ? mainColor : softColor);
    painter->drawText(
        nameRect,
        Qt::AlignLeft | Qt::AlignVCenter,
        boldMetrics.elidedText(index.data(RecentProjectsModel::NameRole).toString(), Qt::ElideRight, nameRect.width())
    );

    if (!right.isEmpty()) {
        const QRect rightRect(area.right() - rightWidth + 1, area.top(), rightWidth, boldMetrics.height());
        painter->setFont(opt.font);
        painter->setPen(rightColor);
        painter->drawText(rightRect, Qt::AlignRight | Qt::AlignVCenter, right);
    }

    const QRect pathRect(area.left(), area.top() + boldMetrics.height() + kLineGap, area.width(), metrics.height());
    painter->setFont(opt.font);
    painter->setPen(softColor);
    painter->drawText(
        pathRect,
        Qt::AlignLeft | Qt::AlignVCenter,
        metrics.elidedText(index.data(RecentProjectsModel::PathRole).toString(), Qt::ElideMiddle, pathRect.width())
    );
    painter->restore();
}

} // namespace editor
