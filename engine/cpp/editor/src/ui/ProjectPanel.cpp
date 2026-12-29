#include "ui/ProjectPanel.hpp"

#include <QApplication>
#include <QBrush>
#include <QFont>
#include <QFormLayout>
#include <QLabel>
#include <QPalette>
#include <QPushButton>
#include <QStandardItem>
#include <QStandardItemModel>
#include <QStyle>
#include <QVBoxLayout>
#include <algorithm>
#include <array>
#include <string>
#include <vector>

#include <QTreeView>

#include "cv-ffi/Vfs.hpp"
#include "project/ProjectService.hpp"

namespace editor {

namespace {

constexpr int kRootRole = Qt::UserRole + 1;        // int: a cv_ffi::vfs::Root
constexpr int kRelRole = Qt::UserRole + 2;         // QString: the path inside the root, "" for the root itself
constexpr int kIsDirRole = Qt::UserRole + 3;       // bool
constexpr int kLoadedRole = Qt::UserRole + 4;      // bool: the children were listed
constexpr int kAvailableRole = Qt::UserRole + 5;   // bool: false when the folder could not be listed
constexpr int kPlaceholderRole = Qt::UserRole + 6; // bool: the empty child that only makes the expand arrow show

struct RootEntry {
    cv_ffi::vfs::Root root;
    const char* name;
};

/// The folders of a project: the ones kept in version control first, then the generated ones.
constexpr std::array<RootEntry, 9> kRoots{
    {
        {.root = cv_ffi::vfs::Root::Assets, .name = "Assets"},
        {.root = cv_ffi::vfs::Root::Config, .name = "Config"},
        {.root = cv_ffi::vfs::Root::Mods, .name = "Mods"},
        {.root = cv_ffi::vfs::Root::Packages, .name = "Packages"},
        {.root = cv_ffi::vfs::Root::Source, .name = "Source"},
        {.root = cv_ffi::vfs::Root::Build, .name = "Build"},
        {.root = cv_ffi::vfs::Root::Cache, .name = "Cache"},
        {.root = cv_ffi::vfs::Root::Logs, .name = "Logs"},
        {.root = cv_ffi::vfs::Root::Temp, .name = "Temp"},
    },
};

QLabel* MakeValueLabel(QWidget* parent)
{
    auto* label = new QLabel(parent);
    label->setTextInteractionFlags(Qt::TextSelectableByMouse);
    label->setWordWrap(true);
    return label;
}

QStandardItem* MakePlaceholder()
{
    auto* item = new QStandardItem;
    item->setData(true, kPlaceholderRole);
    item->setFlags(Qt::NoItemFlags);
    return item;
}

} // namespace

ProjectPanel::ProjectPanel(ProjectService& service, QWidget* parent)
    : QDockWidget(tr("Project"), parent), m_service(service)
{
    setObjectName(QStringLiteral("ProjectPanel"));
    takeSnapshot();

    m_nameLabel = new QLabel(this);
    QFont nameFont = m_nameLabel->font();
    nameFont.setBold(true);
    nameFont.setPointSizeF(nameFont.pointSizeF() * 1.25);
    m_nameLabel->setFont(nameFont);
    m_nameLabel->setTextInteractionFlags(Qt::TextSelectableByMouse);
    m_engineLabel = MakeValueLabel(this);
    m_authorLabel = MakeValueLabel(this);
    m_descriptionLabel = MakeValueLabel(this);
    m_folderLabel = MakeValueLabel(this);
    m_idLabel = MakeValueLabel(this);
    m_warningsLabel = MakeValueLabel(this);

    auto* form = new QFormLayout;
    form->setContentsMargins(0, 0, 0, 0);
    form->addRow(tr("Engine"), m_engineLabel);
    form->addRow(tr("Author"), m_authorLabel);
    form->addRow(tr("About"), m_descriptionLabel);
    form->addRow(tr("Folder"), m_folderLabel);
    form->addRow(tr("Id"), m_idLabel);
    form->addRow(tr("Notes"), m_warningsLabel);

    m_model = new QStandardItemModel(this);
    m_tree = new QTreeView(this);
    m_tree->setModel(m_model);
    m_tree->setHeaderHidden(true);
    m_tree->setEditTriggers(QAbstractItemView::NoEditTriggers);
    m_tree->setUniformRowHeights(true);
    connect(m_tree, &QTreeView::expanded, this, [this](const QModelIndex& index) {
        populate(m_model->itemFromIndex(index));
    });

    auto* refreshButton = new QPushButton(tr("Refresh"), this);
    refreshButton->setAutoDefault(false);
    connect(refreshButton, &QPushButton::clicked, this, &ProjectPanel::refreshTree);

    auto* content = new QWidget(this);
    auto* layout = new QVBoxLayout(content);
    layout->addWidget(m_nameLabel);
    layout->addLayout(form);
    layout->addWidget(m_tree, 1);
    layout->addWidget(refreshButton);
    setWidget(content);

    updateTexts();
    buildTree();

    // Only the manifest of *this* project changes what the panel says; everything else about the project manager
    // (another project opened, this one closed) is the editor getting ready to restart.
    connect(&m_service, &ProjectService::manifestSaved, this, [this](const QString& id) {
        if (id == m_projectId) {
            takeSnapshot();
            updateTexts();
        }
    });
}

void ProjectPanel::takeSnapshot()
{
    const auto& info = m_service.info();
    if (!info) {
        return; // keep what we have
    }
    const QString id = QString::fromStdString(info->id);
    if (!m_projectId.isEmpty() && id != m_projectId) {
        return; // another project: not ours
    }
    m_projectId = id;
    m_name = QString::fromStdString(info->name);
    m_engineVersion = QString::fromStdString(info->engineVersion);
    m_engineOlder = info->engineOlder;
    m_author = info->author ? QString::fromStdString(*info->author) : QString();
    m_description = QString::fromStdString(info->description);
    m_folder = QString::fromStdString(info->rootDir);
    if (m_warnings.isEmpty()) {
        m_warnings = m_service.warnings();
    }
}

void ProjectPanel::updateTexts()
{
    m_nameLabel->setText(m_name);
    m_engineLabel->setText(m_engineOlder ? tr("%1 (older than this engine)").arg(m_engineVersion) : m_engineVersion);
    m_authorLabel->setText(m_author.isEmpty() ? tr("-") : m_author);
    m_descriptionLabel->setText(m_description.isEmpty() ? tr("-") : m_description);
    m_folderLabel->setText(m_folder);
    m_idLabel->setText(m_projectId);
    m_warningsLabel->setText(
        m_warnings.isEmpty() ? tr("none")
                             : tr("%n warning(s) when it was opened", nullptr, static_cast<int>(m_warnings.size()))
    );
    m_warningsLabel->setToolTip(m_warnings.join(QLatin1Char('\n')));
}

QString ProjectPanel::projectName() const
{
    return m_name;
}

QString ProjectPanel::folderText() const
{
    return m_folderLabel->text();
}

QString ProjectPanel::warningsText() const
{
    return m_warningsLabel->text();
}

// -- the tree ---------------------------------------------------------------------------------------------

void ProjectPanel::buildTree()
{
    m_model->clear();
    const QIcon folderIcon = QApplication::style()->standardIcon(QStyle::SP_DirIcon);
    for (const RootEntry& entry : kRoots) {
        auto* item = new QStandardItem(folderIcon, QString::fromLatin1(entry.name));
        item->setData(static_cast<int>(entry.root), kRootRole);
        item->setData(QString(), kRelRole);
        item->setData(true, kIsDirRole);
        item->setData(false, kLoadedRole);
        item->setData(true, kAvailableRole);
        item->appendRow(MakePlaceholder()); // shows the expand arrow; replaced when the folder is listed
        m_model->appendRow(item);
    }
}

void ProjectPanel::refreshTree()
{
    buildTree();
}

void ProjectPanel::populate(QStandardItem* item)
{
    if (item == nullptr || !item->data(kIsDirRole).toBool() || item->data(kLoadedRole).toBool()) {
        return;
    }
    item->setData(true, kLoadedRole);
    item->removeRows(0, item->rowCount());

    const auto root = static_cast<cv_ffi::vfs::Root>(item->data(kRootRole).toInt());
    const std::string rel = item->data(kRelRole).toString().toStdString();
    const auto listed = cv_ffi::vfs::ListDir(root, rel);
    if (!listed) {
        // For example a generated folder that does not exist yet, or no VFS at all.
        item->setData(false, kAvailableRole);
        item->setToolTip(QString::fromStdString(listed.error()));
        item->setForeground(QApplication::palette().brush(QPalette::Disabled, QPalette::Text));
        return;
    }

    struct Child {
        QString name;
        QString rel;
        bool isDir{};
    };
    std::vector<Child> children;
    children.reserve(listed->size());
    for (const std::string& entryRel : *listed) {
        QString relPath = QString::fromStdString(entryRel);
        while (relPath.endsWith(QLatin1Char('/'))) {
            relPath.chop(1);
        }
        const std::string relUtf8 = relPath.toStdString();
        const auto metadata = cv_ffi::vfs::GetMetadata(root, relUtf8);
        children.push_back(
            {.name = relPath.mid(relPath.lastIndexOf(QLatin1Char('/')) + 1),
             .rel = relPath,
             .isDir = metadata && metadata->isDir}
        );
    }
    std::ranges::sort(children, [](const Child& a, const Child& b) {
        if (a.isDir != b.isDir) {
            return a.isDir; // folders first
        }
        return a.name.compare(b.name, Qt::CaseInsensitive) < 0;
    });

    const QStyle* style = QApplication::style();
    const QIcon folderIcon = style->standardIcon(QStyle::SP_DirIcon);
    const QIcon fileIcon = style->standardIcon(QStyle::SP_FileIcon);
    for (const Child& child : children) {
        auto* childItem = new QStandardItem(child.isDir ? folderIcon : fileIcon, child.name);
        childItem->setData(item->data(kRootRole), kRootRole);
        childItem->setData(child.rel, kRelRole);
        childItem->setData(child.isDir, kIsDirRole);
        childItem->setData(false, kLoadedRole);
        childItem->setData(true, kAvailableRole);
        childItem->setToolTip(child.rel);
        if (child.isDir) {
            childItem->appendRow(MakePlaceholder());
        }
        item->appendRow(childItem);
    }
}

QStringList ProjectPanel::rootNames() const
{
    return childNames(QModelIndex());
}

QStringList ProjectPanel::childNames(const QModelIndex& parent) const
{
    QStringList names;
    const int rows = m_model->rowCount(parent);
    for (int row = 0; row < rows; ++row) {
        const QModelIndex child = m_model->index(row, 0, parent);
        if (!child.data(kPlaceholderRole).toBool()) {
            names << child.data(Qt::DisplayRole).toString();
        }
    }
    return names;
}

QModelIndex ProjectPanel::indexOf(const QModelIndex& parent, const QString& name) const
{
    const int rows = m_model->rowCount(parent);
    for (int row = 0; row < rows; ++row) {
        const QModelIndex child = m_model->index(row, 0, parent);
        if (!child.data(kPlaceholderRole).toBool() && child.data(Qt::DisplayRole).toString() == name) {
            return child;
        }
    }
    return {};
}

void ProjectPanel::expand(const QModelIndex& index)
{
    populate(m_model->itemFromIndex(index));
    m_tree->expand(index);
}

bool ProjectPanel::isAvailable(const QModelIndex& index) const
{
    return index.isValid() && index.data(kAvailableRole).toBool();
}

} // namespace editor
