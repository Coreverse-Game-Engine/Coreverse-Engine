#include "ui/WelcomeDialog.hpp"

#include <QDir>
#include <QFileDialog>
#include <QFont>
#include <QHBoxLayout>
#include <QItemSelectionModel>
#include <QKeySequence>
#include <QLabel>
#include <QListView>
#include <QListWidget>
#include <QMessageBox>
#include <QPushButton>
#include <QShortcut>
#include <QStackedWidget>
#include <QStandardPaths>
#include <QVBoxLayout>

#include "project/ProjectService.hpp"
#include "project/RecentProjectsModel.hpp"
#include "ui/NewProjectDialog.hpp"
#include "ui/RecentProjectDelegate.hpp"

namespace editor {

namespace {

constexpr int kListPage = 0;
constexpr int kWarningsPage = 1;

QString StartFolder()
{
    const QString documents = QStandardPaths::writableLocation(QStandardPaths::DocumentsLocation);
    return documents.isEmpty() ? QDir::homePath() : documents;
}

} // namespace

WelcomeDialog::WelcomeDialog(ProjectService& service, QWidget* parent) : QDialog(parent), m_service(service)
{
    setWindowTitle(tr("Coreverse Editor"));
    resize(820, 520);

    // -- the list page ---------------------------------------------------------------------------------------
    auto* title = new QLabel(tr("Coreverse Editor"), this);
    QFont titleFont = title->font();
    titleFont.setPointSizeF(titleFont.pointSizeF() * 1.6);
    titleFont.setBold(true);
    title->setFont(titleFont);

    auto* newButton = new QPushButton(tr("New Project…"), this);
    auto* openFolderButton = new QPushButton(tr("Open Folder…"), this);
    auto* openFileButton = new QPushButton(tr("Open Project File…"), this);
    for (QPushButton* button : {newButton, openFolderButton, openFileButton}) {
        button->setAutoDefault(false);
    }

    auto* leftColumn = new QVBoxLayout;
    leftColumn->addWidget(title);
    leftColumn->addSpacing(12);
    leftColumn->addWidget(newButton);
    leftColumn->addWidget(openFolderButton);
    leftColumn->addWidget(openFileButton);
    leftColumn->addStretch(1);

    auto* recentTitle = new QLabel(tr("Recent projects"), this);
    QFont recentFont = recentTitle->font();
    recentFont.setBold(true);
    recentTitle->setFont(recentFont);

    m_list = new QListView(this);
    m_list->setModel(m_service.recentProjects());
    m_delegate = new RecentProjectDelegate(this);
    m_list->setItemDelegate(m_delegate);
    m_list->setSelectionMode(QAbstractItemView::SingleSelection);
    m_list->setEditTriggers(QAbstractItemView::NoEditTriggers);
    m_list->setUniformItemSizes(true);
    m_list->setMouseTracking(true);

    m_emptyLabel = new QLabel(tr("No recent projects yet.\nCreate a project or open an existing one."), this);
    m_emptyLabel->setAlignment(Qt::AlignCenter);
    m_emptyLabel->setEnabled(false);

    m_openButton = new QPushButton(tr("Open"), this);
    m_openButton->setDefault(true);
    m_forgetButton = new QPushButton(tr("Forget"), this);
    m_removeMissingButton = new QPushButton(tr("Remove missing"), this);
    m_clearButton = new QPushButton(tr("Clear all"), this);
    for (QPushButton* button : {m_forgetButton, m_removeMissingButton, m_clearButton}) {
        button->setAutoDefault(false);
    }
    auto* listButtons = new QHBoxLayout;
    listButtons->addWidget(m_openButton);
    listButtons->addWidget(m_forgetButton);
    listButtons->addStretch(1);
    listButtons->addWidget(m_removeMissingButton);
    listButtons->addWidget(m_clearButton);

    m_status = new QLabel(this);
    m_status->setWordWrap(true);
    m_status->setTextInteractionFlags(Qt::TextSelectableByMouse);

    auto* rightColumn = new QVBoxLayout;
    rightColumn->addWidget(recentTitle);
    rightColumn->addWidget(m_list, 1);
    rightColumn->addWidget(m_emptyLabel, 1);
    rightColumn->addLayout(listButtons);
    rightColumn->addWidget(m_status);

    auto* listPage = new QWidget(this);
    auto* listLayout = new QHBoxLayout(listPage);
    listLayout->addLayout(leftColumn);
    listLayout->addSpacing(16);
    listLayout->addLayout(rightColumn, 1);

    // -- the warnings page -----------------------------------------------------------------------------------
    m_warningsTitle = new QLabel(this);
    m_warningsTitle->setWordWrap(true);
    QFont warningsFont = m_warningsTitle->font();
    warningsFont.setBold(true);
    m_warningsTitle->setFont(warningsFont);
    m_warningsList = new QListWidget(this);
    m_warningsList->setWordWrap(true);
    m_warningsList->setSelectionMode(QAbstractItemView::NoSelection);
    auto* continueButton = new QPushButton(tr("Continue"), this);
    continueButton->setDefault(true);
    auto* backButton = new QPushButton(tr("Back"), this);
    backButton->setAutoDefault(false);
    auto* warningButtons = new QHBoxLayout;
    warningButtons->addStretch(1);
    warningButtons->addWidget(backButton);
    warningButtons->addWidget(continueButton);
    auto* warningsPage = new QWidget(this);
    auto* warningsLayout = new QVBoxLayout(warningsPage);
    warningsLayout->addWidget(m_warningsTitle);
    warningsLayout->addWidget(m_warningsList, 1);
    warningsLayout->addLayout(warningButtons);

    m_pages = new QStackedWidget(this);
    m_pages->insertWidget(kListPage, listPage);
    m_pages->insertWidget(kWarningsPage, warningsPage);
    auto* outer = new QVBoxLayout(this);
    outer->addWidget(m_pages);

    // -- connections -----------------------------------------------------------------------------------------
    connect(newButton, &QPushButton::clicked, this, &WelcomeDialog::showNewProjectDialog);
    connect(openFolderButton, &QPushButton::clicked, this, &WelcomeDialog::browseForFolder);
    connect(openFileButton, &QPushButton::clicked, this, &WelcomeDialog::browseForProjectFile);
    connect(m_openButton, &QPushButton::clicked, this, [this] { openRecent(currentRecent()); });
    connect(m_forgetButton, &QPushButton::clicked, this, [this] { forgetRecent(currentRecent()); });
    connect(m_removeMissingButton, &QPushButton::clicked, this, &WelcomeDialog::removeMissing);
    connect(m_clearButton, &QPushButton::clicked, this, &WelcomeDialog::onClearClicked);
    connect(continueButton, &QPushButton::clicked, this, &WelcomeDialog::continueWithProject);
    connect(backButton, &QPushButton::clicked, this, &WelcomeDialog::backFromWarnings);
    connect(m_list, &QListView::doubleClicked, this, [this](const QModelIndex& index) { openRecent(index.row()); });
    connect(m_list->selectionModel(), &QItemSelectionModel::currentChanged, this, &WelcomeDialog::updateRecentState);
    auto* forgetShortcut = new QShortcut(QKeySequence::Delete, m_list);
    forgetShortcut->setContext(Qt::WidgetShortcut);
    connect(forgetShortcut, &QShortcut::activated, this, [this] { forgetRecent(currentRecent()); });

    RecentProjectsModel* model = m_service.recentProjects();
    connect(model, &QAbstractItemModel::modelReset, this, &WelcomeDialog::updateRecentState);
    connect(model, &QAbstractItemModel::rowsInserted, this, &WelcomeDialog::updateRecentState);
    connect(model, &QAbstractItemModel::rowsRemoved, this, &WelcomeDialog::updateRecentState);

    updateRecentState();
}

// -- opening ----------------------------------------------------------------------------------------------

bool WelcomeDialog::openProject(const QString& path)
{
    const QString trimmed = path.trimmed();
    if (trimmed.isEmpty()) {
        return false;
    }
    const auto opened = m_service.open(trimmed);
    if (!opened) {
        setStatus(ErrorText(opened.error()), true);
        return false;
    }
    setStatus({}, false);
    finishOpen();
    return true;
}

bool WelcomeDialog::openRecent(int row)
{
    const RecentProjectsModel::Entry* entry = m_service.recentProjects()->entryAt(row);
    if (entry == nullptr) {
        return false;
    }
    return openProject(entry->path);
}

void WelcomeDialog::finishOpen()
{
    m_warnings = collectWarnings();
    if (m_warnings.isEmpty()) {
        accept();
        return;
    }
    showWarnings();
}

void WelcomeDialog::showNewProjectDialog()
{
    NewProjectDialog dialog(m_service, this);
    if (dialog.exec() == QDialog::Accepted) {
        setStatus({}, false);
        finishOpen();
    }
}

void WelcomeDialog::browseForFolder()
{
    const QString folder = QFileDialog::getExistingDirectory(this, tr("Open Project Folder"), StartFolder());
    if (!folder.isEmpty()) {
        openProject(folder);
    }
}

void WelcomeDialog::browseForProjectFile()
{
    const QString file = QFileDialog::getOpenFileName(
        this, tr("Open Project File"), StartFolder(), tr("Coreverse projects (*.coreproject);;All files (*)")
    );
    if (!file.isEmpty()) {
        openProject(file);
    }
}

// -- the list ---------------------------------------------------------------------------------------------

void WelcomeDialog::setCurrentRecent(int row)
{
    const QModelIndex index = m_service.recentProjects()->index(row, 0);
    m_list->setCurrentIndex(index);
    updateRecentState();
}

int WelcomeDialog::currentRecent() const
{
    const QModelIndex index = m_list->currentIndex();
    return index.isValid() ? index.row() : -1;
}

int WelcomeDialog::recentCount() const
{
    return m_service.recentProjects()->rowCount();
}

void WelcomeDialog::forgetRecent(int row)
{
    const RecentProjectsModel::Entry* entry = m_service.recentProjects()->entryAt(row);
    if (entry == nullptr) {
        return;
    }
    const QString name = entry->name;
    const auto forgotten = m_service.forgetRecent(entry->id);
    if (!forgotten) {
        setStatus(ErrorText(forgotten.error()), true);
        return;
    }
    setStatus(tr("%1 was taken off the list (the project itself is untouched).").arg(name), false);
}

void WelcomeDialog::clearRecents()
{
    const auto cleared = m_service.clearRecents();
    if (!cleared) {
        setStatus(ErrorText(cleared.error()), true);
        return;
    }
    setStatus(tr("The list of recent projects is empty now."), false);
}

void WelcomeDialog::removeMissing()
{
    const auto removed = m_service.pruneRecents();
    if (!removed) {
        setStatus(ErrorText(removed.error()), true);
        return;
    }
    setStatus(
        *removed == 0 ? tr("No project is missing.")
                      : tr("%n missing project(s) taken off the list.", nullptr, static_cast<int>(*removed)),
        false
    );
}

void WelcomeDialog::onClearClicked()
{
    const auto answer = QMessageBox::question(
        this,
        tr("Clear recent projects"),
        tr("Take every project off the list of recent projects? The projects themselves are not touched."),
        QMessageBox::Yes | QMessageBox::No,
        QMessageBox::No
    );
    if (answer == QMessageBox::Yes) {
        clearRecents();
    }
}

void WelcomeDialog::updateRecentState()
{
    const bool empty = recentCount() == 0;
    m_list->setVisible(!empty);
    m_emptyLabel->setVisible(empty);
    const bool hasCurrent = currentRecent() >= 0;
    m_openButton->setEnabled(hasCurrent);
    m_forgetButton->setEnabled(hasCurrent);
    m_removeMissingButton->setEnabled(!empty);
    m_clearButton->setEnabled(!empty);
}

// -- the warnings page ------------------------------------------------------------------------------------

bool WelcomeDialog::isShowingWarnings() const
{
    return m_pages->currentIndex() == kWarningsPage;
}

void WelcomeDialog::showWarnings()
{
    const auto& info = m_service.info();
    m_warningsTitle->setText(tr("%1 was opened, but there are things to know:")
                                 .arg(info ? QString::fromStdString(info->name) : tr("The project")));
    m_warningsList->clear();
    m_warningsList->addItems(m_warnings);
    m_pages->setCurrentIndex(kWarningsPage);
}

void WelcomeDialog::continueWithProject()
{
    accept();
}

void WelcomeDialog::backFromWarnings()
{
    const auto closed = m_service.close();
    if (!closed) {
        setStatus(ErrorText(closed.error()), true);
    }
    m_warnings.clear();
    m_pages->setCurrentIndex(kListPage);
}

QStringList WelcomeDialog::collectWarnings() const
{
    QStringList warnings = m_service.warnings();
    if (const auto& info = m_service.info(); info) {
        if (info->engineOlder) {
            warnings << tr("%1 was made for an older engine version (%2). It can be opened, and upgraded later.")
                            .arg(QString::fromStdString(info->name), QString::fromStdString(info->engineVersion));
        }
        if (info->manifestMigrated) {
            warnings << tr(
                "The project file was written by an older format version and was converted while it was read."
            );
        }
    }
    if (const auto recents = cv_ffi::project::RecentsErrorMessage(); recents) {
        warnings << tr("The list of recent projects could not be saved: %1").arg(QString::fromStdString(*recents));
    }
    return warnings;
}

// -- status -----------------------------------------------------------------------------------------------

QString WelcomeDialog::statusText() const
{
    return m_status->text();
}

void WelcomeDialog::setStatus(const QString& text, bool isError)
{
    m_status->setText(text);
    m_status->setStyleSheet(isError ? QStringLiteral("color: #c0392b;") : QString());
}

void WelcomeDialog::showEvent(QShowEvent* event)
{
    // A folder can vanish without the project system hearing of it: look again when the list is about to be seen.
    m_service.refreshRecents();
    QDialog::showEvent(event);
}

} // namespace editor
